use std::collections::BTreeSet;

use sqlparser::ast::{
    Cte, Expr, Ident, Join, JoinConstraint, JoinOperator, ObjectName, Spanned, TableAlias,
    TableFactor, TableWithJoins, With,
};
use sqlparser::tokenizer::Span;
use sqlws_ir::{
    BinaryOp, ColumnName, IrError, JoinKind, Literal, OutputSchema, RelationName,
    RelationalExpression, ScalarExpression, TableQualifier, TypeContext, validate_plan,
};

use super::scope::{
    BoundColumn, FromScope, JoinSide, JoinUsingError, TableScope, resolve_unique_column,
};
use super::{Lowerer, QualifiedNameRole, Result, normalize_ident};

#[derive(Clone, Copy)]
struct UsingClause<'j> {
    cols: &'j [ObjectName],
    alias: Option<&'j Ident>,
    span: Span,
}

enum JoinCondition<'j> {
    On(&'j Expr),
    Using(UsingClause<'j>),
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
            // [NOT] MATERIALIZED is a planner hint and never changes the rows a query returns.
            let Cte { alias, query, from, materialized: _, closing_paren_token: _ } = cte;
            let (name, name_span) = self.lower_table_alias(alias)?;
            // PostgreSQL rejects a WITH clause that declares the same query name twice.
            if !declared.insert(name.clone()) {
                let source = IrError::DuplicateTableScope(TableQualifier::unqualified(name));
                return Err(self.ir_error(source, name_span));
            }
            if let Some(from) = from {
                return Err(self.unsupported("CTE FROM clause", from.span));
            }
            // A non-recursive CTE sees outer CTEs and earlier siblings, never itself or later ones.
            scope.ctes.insert(name, scope.lower_query(query)?);
        }
        Ok(scope)
    }

    pub(super) fn lower_from(
        &self,
        from: &[TableWithJoins],
        select_span: Span,
    ) -> Result<(RelationalExpression, FromScope)> {
        let Some((first, rest)) = from.split_first() else {
            return Err(self.unsupported("SELECT without FROM", select_span));
        };
        let (mut plan, mut from_scope) = self.lower_join_chain(first)?;
        for item in rest {
            let (right, right_scope) = self.lower_join_chain(item)?;
            from_scope = from_scope.extend_cross(right_scope).map_err(|name| {
                self.ir_error(IrError::DuplicateTableScope(name), item.relation.span())
            })?;
            plan = RelationalExpression::Join {
                kind: JoinKind::Inner,
                left: Box::new(plan),
                right: Box::new(right),
                on: ScalarExpression::Literal(Literal::Bool(true)),
            };
        }
        Ok((plan, from_scope))
    }

    fn lower_join_chain(
        &self,
        table_with_joins: &TableWithJoins,
    ) -> Result<(RelationalExpression, FromScope)> {
        let (mut plan, first_table, _) = self.lower_table_factor(&table_with_joins.relation)?;
        let mut from_scope = FromScope::from_table(first_table);
        for join in &table_with_joins.joins {
            let (kind, condition) = self.join_kind_and_constraint(join)?;
            let (right, right_table, scope_span) = self.lower_table_factor(&join.relation)?;
            if from_scope.has_scope(&right_table.scope_name) {
                let source = IrError::DuplicateTableScope(right_table.scope_name);
                return Err(self.ir_error(source, scope_span));
            }
            let (on, next_scope) = match condition {
                JoinCondition::On(on_expr) => {
                    let combined = from_scope.extend_on(right_table);
                    let on =
                        self.lower_row_expr(on_expr, &self.join_scope(&plan, &right), &combined)?;
                    (on, combined)
                }
                JoinCondition::Using(using) => {
                    self.lower_join_using(from_scope, right_table, using)?
                }
            };
            from_scope = next_scope;
            plan = RelationalExpression::Join {
                kind,
                left: Box::new(plan),
                right: Box::new(right),
                on,
            };
        }
        Ok((plan, from_scope))
    }

    fn lower_join_using(
        &self,
        left_scope: FromScope,
        right_table: TableScope,
        using: UsingClause<'_>,
    ) -> Result<(ScalarExpression, FromScope)> {
        let alias_name =
            self.check_using_alias(&left_scope, &right_table.scope_name, using.alias)?;
        let mut seen = BTreeSet::new();
        let mut merged = Vec::with_capacity(using.cols.len());
        let mut predicate: Option<ScalarExpression> = None;
        for col in using.cols {
            let (bound, eq) = self.lower_using_column(&left_scope, &right_table, col, &mut seen)?;
            predicate = Some(match predicate {
                None => eq,
                Some(acc) => ScalarExpression::Binary {
                    op: BinaryOp::And,
                    left: Box::new(acc),
                    right: Box::new(eq),
                },
            });
            merged.push(bound);
        }
        let Some(on) = predicate else {
            return Err(self.unsupported("empty JOIN USING column list", using.span));
        };
        let next_scope = left_scope.extend_using(right_table, merged, alias_name);
        Ok((on, next_scope))
    }

    fn check_using_alias(
        &self,
        left_scope: &FromScope,
        right_scope_name: &TableQualifier,
        alias: Option<&Ident>,
    ) -> Result<Option<RelationName>> {
        let Some(ident) = alias else {
            return Ok(None);
        };
        let name = RelationName::new(normalize_ident(ident));
        let qualifier = TableQualifier::unqualified(name.clone());
        if left_scope.has_scope(&qualifier) || right_scope_name.conflicts_with(&qualifier) {
            return Err(self.ir_error(IrError::DuplicateTableScope(qualifier), ident.span));
        }
        Ok(Some(name))
    }

    fn lower_using_column(
        &self,
        left_scope: &FromScope,
        right_table: &TableScope,
        col: &ObjectName,
        seen: &mut BTreeSet<ColumnName>,
    ) -> Result<(BoundColumn, ScalarExpression)> {
        let ident = self.single_ident(col, "qualified column name in JOIN USING")?;
        let name = ColumnName::new(normalize_ident(ident));
        if !seen.insert(name.clone()) {
            return Err(self.join_using_error(JoinUsingError::DuplicateColumn(name), ident.span));
        }
        let left = resolve_unique_column(left_scope.visible(), &name, JoinSide::Left)
            .map_err(|source| self.join_using_error(source, ident.span))?;
        let right = resolve_unique_column(&right_table.columns, &name, JoinSide::Right)
            .map_err(|source| self.join_using_error(source, ident.span))?;
        if left.ty != right.ty {
            let source = IrError::TypeMismatch {
                expected: left.ty,
                actual: right.ty,
                context: TypeContext::EqualityComparison,
            };
            return Err(self.ir_error(source, ident.span));
        }
        let eq = ScalarExpression::Binary {
            op: BinaryOp::Eq,
            left: Box::new(ScalarExpression::Column(left.target.clone())),
            right: Box::new(ScalarExpression::Column(right.target.clone())),
        };
        // SQL INNER/LEFT JOIN USING represents a same-typed merged column as the left input column.
        let merged = BoundColumn { name, target: left.target.clone(), ty: left.ty, merged: true };
        Ok((merged, eq))
    }

    fn join_scope(
        &self,
        left: &RelationalExpression,
        right: &RelationalExpression,
    ) -> OutputSchema {
        let left_scope = self.static_scope(left);
        let right_scope = self.static_scope(right);
        let mut columns = left_scope.columns;
        columns.extend(right_scope.columns);
        let mut scopes = left_scope.scopes;
        scopes.extend(right_scope.scopes);
        OutputSchema::with_scopes(columns, scopes)
    }

    fn join_kind_and_constraint<'j>(
        &self,
        join: &'j Join,
    ) -> Result<(JoinKind, JoinCondition<'j>)> {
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
            JoinConstraint::On(expr) => Ok((kind, JoinCondition::On(expr))),
            JoinConstraint::Using(cols) => Ok((
                kind,
                JoinCondition::Using(UsingClause { cols, alias: None, span: constraint.span() }),
            )),
            JoinConstraint::UsingAlias(cols, alias) => Ok((
                kind,
                JoinCondition::Using(UsingClause {
                    cols,
                    alias: Some(alias),
                    span: constraint.span(),
                }),
            )),
            JoinConstraint::Natural => {
                Err(self.unsupported_or("NATURAL JOIN", constraint.span(), join_span))
            }
            JoinConstraint::None => {
                Err(self.unsupported("JOIN without ON or USING clause", join_span))
            }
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
            return self.lower_derived_table(factor, factor_span);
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

        let qualifier = self.table_qualifier(name, QualifiedNameRole::Table)?;
        let name_span = name.span();
        let (alias_name, scope_span) = match alias {
            Some(table_alias) => {
                let (alias_name, alias_span) = self.lower_table_alias(table_alias)?;
                (Some(alias_name), alias_span)
            }
            None => (None, name_span),
        };
        let (plan, table_scope) = self.resolve_table_relation(&qualifier, alias_name, name_span)?;
        Ok((plan, table_scope, scope_span))
    }

    // A subquery in FROM is a CTE without a name of its own: it sees the CTEs in scope but none of
    // its sibling FROM items, unless LATERAL, which is not supported.
    fn lower_derived_table(
        &self,
        factor: &TableFactor,
        factor_span: Span,
    ) -> Result<(RelationalExpression, TableScope, Span)> {
        let TableFactor::Derived { lateral, subquery, alias, sample } = factor else {
            return Err(self.unsupported("non-table FROM item", factor_span));
        };
        let clauses = [
            (lateral.then_some(factor_span), "LATERAL subquery"),
            (sample.is_some().then_some(factor_span), "TABLESAMPLE"),
        ];
        self.reject_clauses(factor_span, clauses)?;
        let Some(table_alias) = alias else {
            return Err(self.unsupported("subquery in FROM without an alias", factor_span));
        };
        let (alias_name, alias_span) = self.lower_table_alias(table_alias)?;
        let lowered = self.lower_query(subquery)?;
        let plan = RelationalExpression::Rename {
            input: Box::new(lowered.plan),
            alias: alias_name.clone(),
        };
        let scope_name = TableQualifier::unqualified(alias_name);
        Ok((plan, TableScope::from_schema(scope_name, &lowered.output_schema), alias_span))
    }

    fn resolve_table_relation(
        &self,
        qualifier: &TableQualifier,
        alias_name: Option<RelationName>,
        table_span: Span,
    ) -> Result<(RelationalExpression, TableScope)> {
        // An unqualified FROM name binds to an in-scope CTE before searching `search_path`;
        // a schema-qualified `s.t` bypasses CTEs and reads the base table directly.
        if qualifier.schema().is_none()
            && let Some(cte) = self.ctes.get(qualifier.name())
        {
            let scope_rel = alias_name.unwrap_or_else(|| qualifier.name().clone());
            let plan = RelationalExpression::Rename {
                input: Box::new(cte.plan.clone()),
                alias: scope_rel.clone(),
            };
            let scope_name = TableQualifier::unqualified(scope_rel);
            return Ok((plan, TableScope::from_schema(scope_name, &cte.output_schema)));
        }
        let table = self
            .session
            .resolve_table(self.catalog, qualifier)
            .map_err(|source| self.ir_error(source, table_span))?;
        let scope_name = alias_name
            .as_ref()
            .map_or_else(|| table.qualifier(), |alias| TableQualifier::unqualified(alias.clone()));
        let plan = RelationalExpression::Scan { table, alias: alias_name };
        let schema = validate_plan(self.catalog, &plan)
            .map_err(|source| self.ir_error(source, table_span))?;
        Ok((plan, TableScope::from_schema(scope_name, &schema)))
    }

    fn lower_table_alias(&self, table_alias: &TableAlias) -> Result<(RelationName, Span)> {
        let TableAlias { explicit: _, name, columns, at } = table_alias;
        let alias_span = table_alias.span();
        let clauses = [
            ((!columns.is_empty()).then_some(alias_span), "table column aliases"),
            (at.is_some().then_some(alias_span), "table AT alias"),
        ];
        self.reject_clauses(alias_span, clauses)?;
        Ok((RelationName::new(normalize_ident(name)), name.span))
    }
}
