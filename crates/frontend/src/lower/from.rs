use std::collections::BTreeSet;

use sqlparser::ast::{
    Cte, Expr, Join, JoinConstraint, JoinOperator, Spanned, TableAlias, TableFactor,
    TableWithJoins, With,
};
use sqlparser::tokenizer::Span;
use sqlws_ir::{ColumnName, IrError, JoinKind, RelationalExpression, TableName};

use super::{LoweredQuery, Lowerer, Result, normalize_ident};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct TableScope {
    pub(super) scope_name: TableName,
    pub(super) table: TableName,
}

impl Lowerer<'_> {
    pub(super) fn lower_with(&self, with: &With) -> Result<Self> {
        let With { with_token: _, recursive, cte_tables } = with;
        if *recursive {
            return Err(self.unsupported("WITH RECURSIVE", with.span()));
        }
        let mut scope = self.clone();
        let mut declared = BTreeSet::new();
        for cte in cte_tables {
            let (name, name_span) = self.lower_table_alias(&cte.alias)?;
            // PostgreSQL rejects a WITH clause that declares the same query name twice.
            if !declared.insert(name.clone()) {
                return Err(self.ir_error(IrError::DuplicateTableScope(name), name_span));
            }
            // A non-recursive CTE sees outer CTEs and earlier siblings, never itself or later ones.
            let lowered = scope.lower_cte_query(cte)?;
            scope.ctes.insert(name, lowered);
        }
        Ok(scope)
    }

    fn lower_cte_query(&self, cte: &Cte) -> Result<LoweredQuery> {
        // [NOT] MATERIALIZED is a planner hint and never changes the rows a query returns.
        let Cte { alias: _, query, from, materialized: _, closing_paren_token: _ } = cte;
        if let Some(from) = from {
            return Err(self.unsupported("CTE FROM clause", from.span));
        }
        self.lower_query(query)
    }

    pub(super) fn scope_columns(&self, table: &TableName) -> Option<Vec<ColumnName>> {
        if let Some(cte) = self.ctes.get(table) {
            return Some(cte.output_schema.columns.iter().map(|col| col.name.clone()).collect());
        }
        let schema = self.catalog.table(table)?;
        Some(schema.columns.iter().map(|col| col.name.clone()).collect())
    }

    pub(super) fn lower_from(
        &self,
        from: &[TableWithJoins],
        select_span: Span,
    ) -> Result<(RelationalExpression, Vec<TableScope>)> {
        let table_with_joins = match from {
            [] => return Err(self.unsupported("SELECT without FROM", select_span)),
            [single] => single,
            [_, second, ..] => {
                return Err(
                    self.unsupported("comma-separated FROM (implicit cross join)", second.span())
                );
            }
        };
        let (mut plan, first_scope, _) = self.lower_table_factor(&table_with_joins.relation)?;
        let mut scopes = vec![first_scope];
        for join in &table_with_joins.joins {
            let (kind, on_expr) = self.join_kind_and_on(join)?;
            let (right, right_scope, scope_span) = self.lower_table_factor(&join.relation)?;
            if scopes.iter().any(|scope| scope.scope_name == right_scope.scope_name) {
                let source = IrError::DuplicateTableScope(right_scope.scope_name);
                return Err(self.ir_error(source, scope_span));
            }
            let on = self.lower_row_expr(on_expr)?;
            scopes.push(right_scope);
            plan = RelationalExpression::Join {
                kind,
                left: Box::new(plan),
                right: Box::new(right),
                on,
            };
        }
        Ok((plan, scopes))
    }

    fn join_kind_and_on<'j>(&self, join: &'j Join) -> Result<(JoinKind, &'j Expr)> {
        let join_span = join.span();
        if join.global {
            return Err(self.unsupported("GLOBAL JOIN", join_span));
        }
        #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
        let (kind, constraint) = match &join.join_operator {
            JoinOperator::Join(constraint) | JoinOperator::Inner(constraint) => {
                (JoinKind::Inner, constraint)
            }
            JoinOperator::Left(constraint) | JoinOperator::LeftOuter(constraint) => {
                (JoinKind::Left, constraint)
            }
            _ => {
                return Err(self.unsupported_or(
                    "unsupported JOIN type (only INNER JOIN and LEFT JOIN are supported)",
                    join.join_operator.span(),
                    join_span,
                ));
            }
        };
        match constraint {
            JoinConstraint::On(expr) => Ok((kind, expr)),
            JoinConstraint::Using(_) | JoinConstraint::UsingAlias(_, _) => {
                Err(self.unsupported_or("JOIN USING", constraint.span(), join_span))
            }
            JoinConstraint::Natural => {
                Err(self.unsupported_or("NATURAL JOIN", constraint.span(), join_span))
            }
            JoinConstraint::None => Err(self.unsupported("JOIN without ON clause", join_span)),
        }
    }

    fn lower_table_factor(
        &self,
        factor: &TableFactor,
    ) -> Result<(RelationalExpression, TableScope, Span)> {
        let factor_span = factor.span();
        let TableFactor::Table {
            name,
            alias,
            args,
            with_hints,
            version,
            with_ordinality,
            partitions,
            json_path,
            sample,
            index_directives,
            inheritance,
        } = factor
        else {
            return Err(self.unsupported("non-table FROM item", factor_span));
        };
        let clauses = [
            (args.is_some().then_some(factor_span), "table-valued function"),
            ((!with_hints.is_empty()).then_some(factor_span), "table hints"),
            (version.is_some().then_some(factor_span), "table version"),
            ((*with_ordinality).then_some(factor_span), "WITH ORDINALITY"),
            ((!partitions.is_empty()).then_some(factor_span), "table partitions"),
            (json_path.is_some().then_some(factor_span), "table JSON path"),
            (sample.is_some().then_some(factor_span), "TABLESAMPLE"),
            ((!index_directives.is_empty()).then_some(factor_span), "index directives"),
            (inheritance.is_some().then_some(factor_span), "table inheritance modifier"),
        ];
        self.reject_clauses(factor_span, clauses)?;

        let table_ident = self.single_ident(name, "multi-part table name")?;
        let table = TableName::new(normalize_ident(table_ident));
        let (alias_name, scope_name, scope_span) = match alias {
            Some(table_alias) => {
                let (alias_name, alias_span) = self.lower_table_alias(table_alias)?;
                (Some(alias_name.clone()), alias_name, alias_span)
            }
            None => (None, table.clone(), table_ident.span),
        };
        // A CTE name shadows a catalog table of the same name.
        let plan = match self.ctes.get(&table) {
            Some(cte) => RelationalExpression::Rename {
                input: Box::new(cte.plan.clone()),
                alias: scope_name.clone(),
            },
            None => RelationalExpression::Scan { table: table.clone(), alias: alias_name },
        };
        Ok((plan, TableScope { scope_name, table }, scope_span))
    }

    fn lower_table_alias(&self, table_alias: &TableAlias) -> Result<(TableName, Span)> {
        let TableAlias { explicit: _, name, columns, at } = table_alias;
        let alias_span = table_alias.span();
        let clauses = [
            ((!columns.is_empty()).then_some(alias_span), "table column aliases"),
            (at.is_some().then_some(alias_span), "table AT alias"),
        ];
        self.reject_clauses(alias_span, clauses)?;
        Ok((TableName::new(normalize_ident(name)), name.span))
    }
}
