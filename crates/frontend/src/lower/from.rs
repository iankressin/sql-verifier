use ir::{IrError, JoinKind, RelationalExpression, TableName};
use sqlparser::ast::{
    Expr, Join, JoinConstraint, JoinOperator, Spanned, TableAlias, TableFactor, TableWithJoins,
};

use crate::error::FrontendError;
use crate::span::TextSpan;

use super::expr::{RowScope, lower_expr};
use super::{
    normalize_ident, reject_first_present, single_ident_from_object_name, sql_span, unspanned,
    unsupported,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct TableScope {
    pub(super) scope_name: TableName,
    pub(super) table: TableName,
}

pub(super) fn lower_from(
    sql: &str,
    from: &[TableWithJoins],
    select_span: Option<TextSpan>,
) -> Result<(RelationalExpression, Vec<TableScope>), FrontendError> {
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
    let mut scopes = vec![first_scope];
    for join in &table_with_joins.joins {
        plan = lower_join(sql, plan, join, &mut scopes)?;
    }
    Ok((plan, scopes))
}

fn lower_join(
    sql: &str,
    left: RelationalExpression,
    join: &Join,
    scopes: &mut Vec<TableScope>,
) -> Result<RelationalExpression, FrontendError> {
    let (kind, on_expr) = join_kind_and_on(sql, join)?;
    let (right, right_scope, scope_span) = lower_table_factor(sql, &join.relation)?;
    if scopes.iter().any(|scope| scope.scope_name == right_scope.scope_name) {
        return Err(FrontendError::SpannedIr {
            source: IrError::DuplicateTableScope(right_scope.scope_name),
            span: scope_span,
        });
    }
    let on = lower_expr(sql, on_expr, &mut RowScope)?;
    scopes.push(right_scope);
    Ok(RelationalExpression::Join { kind, left: Box::new(left), right: Box::new(right), on })
}

fn join_kind_and_on<'a>(sql: &str, join: &'a Join) -> Result<(JoinKind, &'a Expr), FrontendError> {
    let join_span = sql_span(sql, join.span());
    if join.global {
        return Err(unsupported("GLOBAL JOIN", join_span));
    }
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
        (unspanned(args.is_some()), "table-valued function"),
        (unspanned(!with_hints.is_empty()), "table hints"),
        (unspanned(version.is_some()), "table version"),
        (unspanned(*with_ordinality), "WITH ORDINALITY"),
        (unspanned(!partitions.is_empty()), "table partitions"),
        (unspanned(json_path.is_some()), "table JSON path"),
        (unspanned(sample.is_some()), "TABLESAMPLE"),
        (unspanned(!index_directives.is_empty()), "index directives"),
        (unspanned(inheritance.is_some()), "table inheritance modifier"),
    ];
    reject_first_present(sql, factor_span, modifiers)?;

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
    Ok((plan, TableScope { scope_name, table }, scope_span))
}

fn lower_table_alias(
    sql: &str,
    table_alias: &TableAlias,
) -> Result<(TableName, Option<TextSpan>), FrontendError> {
    let TableAlias { explicit: _, name, columns, at } = table_alias;
    let modifiers = [
        (unspanned(!columns.is_empty()), "table column aliases"),
        (unspanned(at.is_some()), "table AT alias"),
    ];
    reject_first_present(sql, sql_span(sql, table_alias.span()), modifiers)?;
    Ok((TableName::new(normalize_ident(name)), sql_span(sql, name.span)))
}
