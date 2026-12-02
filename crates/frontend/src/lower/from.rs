use std::collections::BTreeSet;

use ir::{IrError, JoinKind, RelationalExpression, TableName};
use sqlparser::ast::{
    Expr, Join, JoinConstraint, JoinOperator, Spanned, TableAlias, TableFactor, TableWithJoins,
};

use crate::error::FrontendError;
use crate::span::TextSpan;

use super::expr::lower_scalar_expr;
use super::{normalize_ident, single_ident_from_object_name, sql_span, unsupported};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TableScope {
    pub(crate) scope_name: TableName,
    pub(crate) table: TableName,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LoweredFrom {
    pub(super) plan: RelationalExpression,
    pub(super) scopes: Vec<TableScope>,
}

pub(super) fn lower_from(
    sql: &str,
    from: &[TableWithJoins],
    select_span: Option<TextSpan>,
) -> Result<LoweredFrom, FrontendError> {
    let table_with_joins = match from {
        [] => return Err(unsupported("SELECT without FROM", select_span)),
        [single] => single,
        [_, second, ..] => {
            return Err(unsupported(
                "comma-separated FROM (implicit cross join)",
                sql_span(sql, second.span()),
            ));
        }
    };
    let (mut plan, first_scope, _) = lower_table_factor(sql, &table_with_joins.relation)?;
    let mut seen_scopes = BTreeSet::new();
    seen_scopes.insert(first_scope.scope_name.clone());
    let mut scopes = vec![first_scope];

    for join in &table_with_joins.joins {
        plan = lower_join(sql, plan, join, &mut seen_scopes, &mut scopes)?;
    }
    Ok(LoweredFrom { plan, scopes })
}

fn lower_join(
    sql: &str,
    left: RelationalExpression,
    join: &Join,
    seen_scopes: &mut BTreeSet<TableName>,
    scopes: &mut Vec<TableScope>,
) -> Result<RelationalExpression, FrontendError> {
    if join.global {
        return Err(unsupported("GLOBAL JOIN", sql_span(sql, join.span())));
    }
    let (kind, on_expr) = extract_join_kind_and_on(sql, join)?;
    let (right, right_scope, scope_span) = lower_table_factor(sql, &join.relation)?;
    if !seen_scopes.insert(right_scope.scope_name.clone()) {
        return Err(FrontendError::SpannedIr {
            source: IrError::DuplicateTableScope(right_scope.scope_name),
            span: scope_span,
        });
    }
    let on = lower_scalar_expr(sql, on_expr)?;
    scopes.push(right_scope);
    Ok(RelationalExpression::Join { kind, left: Box::new(left), right: Box::new(right), on })
}

fn extract_join_kind_and_on<'a>(
    sql: &str,
    join: &'a Join,
) -> Result<(JoinKind, &'a Expr), FrontendError> {
    let join_span = sql_span(sql, join.span());
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    let (kind, constraint) = match &join.join_operator {
        JoinOperator::Join(constraint) | JoinOperator::Inner(constraint) => {
            (JoinKind::Inner, constraint)
        }
        JoinOperator::Left(constraint) | JoinOperator::LeftOuter(constraint) => {
            (JoinKind::Left, constraint)
        }
        _ => {
            return Err(unsupported(
                "unsupported JOIN type (only INNER JOIN and LEFT JOIN are supported)",
                sql_span(sql, join.join_operator.span()).or(join_span),
            ));
        }
    };
    let constraint_span = sql_span(sql, constraint.span()).or(join_span);
    match constraint {
        JoinConstraint::On(expr) => Ok((kind, expr)),
        JoinConstraint::Using(_) | JoinConstraint::UsingAlias(_, _) => {
            Err(unsupported("JOIN USING", constraint_span))
        }
        JoinConstraint::Natural => Err(unsupported("NATURAL JOIN", constraint_span)),
        JoinConstraint::None => Err(unsupported("JOIN without ON clause", join_span)),
    }
}

fn lower_table_factor(
    sql: &str,
    factor: &TableFactor,
) -> Result<(RelationalExpression, TableScope, Option<TextSpan>), FrontendError> {
    let factor_span = sql_span(sql, factor.span());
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
        return Err(unsupported("non-table FROM item", factor_span));
    };

    let modifiers = [
        (args.is_some(), "table-valued function"),
        (!with_hints.is_empty(), "table hints"),
        (version.is_some(), "table version"),
        (*with_ordinality, "WITH ORDINALITY"),
        (!partitions.is_empty(), "table partitions"),
        (json_path.is_some(), "table JSON path"),
        (sample.is_some(), "TABLESAMPLE"),
        (!index_directives.is_empty(), "index directives"),
        (inheritance.is_some(), "table inheritance modifier"),
    ];
    for (present, construct) in modifiers {
        if present {
            return Err(unsupported(construct, factor_span));
        }
    }

    let table_ident = single_ident_from_object_name(sql, name, "multi-part table name")?;
    let table = TableName::new(normalize_ident(table_ident));
    let (alias_name, scope_name, scope_span) = match alias {
        Some(table_alias) => {
            let (alias_name, alias_span) = lower_table_alias(sql, table_alias)?;
            (Some(alias_name.clone()), alias_name, alias_span)
        }
        None => (None, table.clone(), sql_span(sql, table_ident.span)),
    };
    let plan = RelationalExpression::Scan { table: table.clone(), alias: alias_name };
    let scope = TableScope { scope_name, table };
    Ok((plan, scope, scope_span))
}

fn lower_table_alias(
    sql: &str,
    table_alias: &TableAlias,
) -> Result<(TableName, Option<TextSpan>), FrontendError> {
    let TableAlias { explicit: _, name, columns, at } = table_alias;
    let alias_span = sql_span(sql, table_alias.span());
    if !columns.is_empty() {
        return Err(unsupported("table column aliases", alias_span));
    }
    if at.is_some() {
        return Err(unsupported("table AT alias", alias_span));
    }
    Ok((TableName::new(normalize_ident(name)), sql_span(sql, name.span)))
}
