mod aggregate;
mod expr;
pub(crate) mod from;

use ir::{
    Catalog, ColumnName, ColumnRef, IrError, OutputSchema, ProjectionItem, RelationalExpression,
    ScalarExpression, TableName, VerificationSpec, validate_plan, validate_spec,
};
use sqlparser::ast::{
    Distinct, Expr, GroupByExpr, Ident, ObjectName, ObjectNamePart, Query, Select, SelectFlavor,
    SelectItem, SelectItemQualifiedWildcardKind, SetExpr, Spanned, Statement,
    WildcardAdditionalOptions,
};
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::Span;

use crate::directives::{SpannedLaw, parse_sql_directives};
use crate::error::{ErrorSource, FrontendError};
use crate::schema::SchemaSpec;
use crate::span::{TextSpan, from_sqlparser_span};

use self::from::TableScope;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoweredQuery {
    pub plan: RelationalExpression,
    pub output_schema: OutputSchema,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreparedQuery {
    pub plan: RelationalExpression,
    pub output_schema: OutputSchema,
    pub spec: VerificationSpec,
}

#[derive(Debug)]
struct ProjectionContext<'a> {
    sql: &'a str,
    catalog: &'a Catalog,
    scopes: &'a [TableScope],
}

/// Parses and lowers a single SQL `SELECT` statement into a validated relational IR plan.
///
/// # Errors
/// Returns [`FrontendError`] if the SQL fails to parse, contains zero or multiple statements,
/// uses an unsupported construct, omits a required column alias, or fails IR plan validation.
pub fn parse_and_lower_sql(sql: &str, catalog: &Catalog) -> Result<LoweredQuery, FrontendError> {
    let dialect = PostgreSqlDialect {};
    let statements = Parser::parse_sql(&dialect, sql)
        .map_err(|err| FrontendError::SqlParse { message: err.to_string(), span: None })?;
    let count = statements.len();
    let mut iter = statements.into_iter();
    let Some(first) = iter.next() else {
        return Err(FrontendError::EmptyQuery);
    };
    if let Some(second) = iter.next() {
        return Err(FrontendError::MultipleStatements {
            count,
            span: sql_span(sql, second.span()),
        });
    }
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    let query = match first {
        Statement::Query(query) => query,
        other => {
            return Err(unsupported("non-SELECT statement", sql_span(sql, other.span())));
        }
    };
    lower_query(sql, catalog, &query)
}

/// Parses query directives and SQL, resolves verification bounds, validates schema, axioms, plan,
/// and each declared law, and returns a ready-to-verify [`PreparedQuery`].
///
/// # Errors
/// Returns [`FrontendError`] if directives are invalid or declare no laws, the effective bound is
/// zero, SQL parsing or lowering fails, or IR validation fails on the schema, axioms, or laws.
pub fn prepare_query(
    sql: &str,
    schema: &SchemaSpec,
    cli_bound_override: Option<usize>,
) -> Result<PreparedQuery, FrontendError> {
    let directives = parse_sql_directives(sql)?;
    if directives.laws.is_empty() {
        return Err(FrontendError::NoLawsDeclared);
    }
    let max_bound =
        resolve_max_bound(cli_bound_override, directives.bound_override, schema.default_max_bound)?;
    let lowered = parse_and_lower_sql(sql, &schema.catalog)?;

    let schema_spec = VerificationSpec {
        catalog: schema.catalog.clone(),
        axioms: schema.axioms.clone(),
        laws: Vec::new(),
        max_bound,
    };
    validate_spec(&schema_spec, &lowered.output_schema).map_err(FrontendError::SchemaIr)?;
    validate_spanned_laws(&schema.catalog, &lowered.output_schema, &directives.laws, max_bound)?;

    let laws = directives.laws.into_iter().map(|spanned| spanned.law).collect();
    let spec = VerificationSpec {
        catalog: schema.catalog.clone(),
        axioms: schema.axioms.clone(),
        laws,
        max_bound,
    };
    validate_spec(&spec, &lowered.output_schema)
        .map_err(|source| FrontendError::SpannedIr { source, span: None })?;
    Ok(PreparedQuery { plan: lowered.plan, output_schema: lowered.output_schema, spec })
}

fn resolve_max_bound(
    cli_bound_override: Option<usize>,
    directive_bound: Option<(usize, TextSpan)>,
    schema_default_bound: usize,
) -> Result<usize, FrontendError> {
    let (max_bound, source, span) = if let Some(bound) = cli_bound_override {
        (bound, ErrorSource::Query, None)
    } else if let Some((bound, span)) = directive_bound {
        (bound, ErrorSource::Query, Some(span))
    } else {
        (schema_default_bound, ErrorSource::Schema, None)
    };
    if max_bound == 0 {
        return Err(FrontendError::InvalidBound { max_bound: 0, source, span });
    }
    Ok(max_bound)
}

fn validate_spanned_laws(
    catalog: &Catalog,
    output_schema: &OutputSchema,
    laws: &[SpannedLaw],
    max_bound: usize,
) -> Result<(), FrontendError> {
    for spanned_law in laws {
        let single_law_spec = VerificationSpec {
            catalog: catalog.clone(),
            axioms: Vec::new(),
            laws: vec![spanned_law.law.clone()],
            max_bound,
        };
        validate_spec(&single_law_spec, output_schema)
            .map_err(|source| FrontendError::SpannedIr { source, span: Some(spanned_law.span) })?;
    }
    Ok(())
}

fn lower_query(sql: &str, catalog: &Catalog, query: &Query) -> Result<LoweredQuery, FrontendError> {
    let query_span = sql_span(sql, query.span());
    reject_unsupported_query_clauses(sql, query, query_span)?;
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    let select = match query.body.as_ref() {
        SetExpr::Select(select) => select,
        SetExpr::Query(inner) => {
            return Err(unsupported("parenthesized query", sql_span(sql, inner.span())));
        }
        SetExpr::SetOperation { .. } => {
            return Err(unsupported(
                "set operation (UNION/INTERSECT/EXCEPT)",
                sql_span(sql, query.body.span()),
            ));
        }
        SetExpr::Values(_) => {
            return Err(unsupported("VALUES query", sql_span(sql, query.body.span())));
        }
        other => {
            return Err(unsupported("unsupported query body", sql_span(sql, other.span())));
        }
    };
    lower_select(sql, catalog, select)
}

fn reject_unsupported_query_clauses(
    sql: &str,
    query: &Query,
    query_span: Option<TextSpan>,
) -> Result<(), FrontendError> {
    let Query {
        with,
        body: _,
        order_by,
        limit_clause,
        fetch,
        locks,
        for_clause,
        settings,
        format_clause,
        pipe_operators,
    } = query;
    if let Some(clause) = with {
        return Err(unsupported("WITH (CTE)", sql_span(sql, clause.span()).or(query_span)));
    }
    if let Some(clause) = order_by {
        return Err(unsupported("ORDER BY", sql_span(sql, clause.span()).or(query_span)));
    }
    if let Some(clause) = limit_clause {
        return Err(unsupported("LIMIT/OFFSET", sql_span(sql, clause.span()).or(query_span)));
    }
    if let Some(clause) = fetch {
        return Err(unsupported("FETCH", sql_span(sql, clause.span()).or(query_span)));
    }
    if !locks.is_empty() {
        return Err(unsupported("locking clause", query_span));
    }
    if for_clause.is_some() {
        return Err(unsupported("FOR clause", query_span));
    }
    if let Some(setting_list) = settings {
        let span = setting_list.first().and_then(|s| sql_span(sql, s.span())).or(query_span);
        return Err(unsupported("SETTINGS", span));
    }
    if format_clause.is_some() {
        return Err(unsupported("FORMAT", query_span));
    }
    if !pipe_operators.is_empty() {
        return Err(unsupported("pipe operator", query_span));
    }
    Ok(())
}

fn lower_select(
    sql: &str,
    catalog: &Catalog,
    select: &Select,
) -> Result<LoweredQuery, FrontendError> {
    let select_span = sql_span(sql, select.span());
    reject_unsupported_select_header(sql, select, select_span)?;
    reject_unsupported_select_tail(sql, select, select_span)?;
    let is_distinct = extract_distinct(sql, select.distinct.as_ref(), select_span)?;
    let group_by = extract_group_by(sql, &select.group_by, select_span)?;

    // SQL logical evaluation order: FROM/JOIN -> WHERE -> GROUP BY/aggregate -> SELECT -> DISTINCT.
    let lowered_from = from::lower_from(sql, &select.from, select_span)?;
    let mut plan = lowered_from.plan;
    if let Some(predicate_expr) = &select.selection {
        let predicate = expr::lower_scalar_expr(sql, predicate_expr)?;
        plan = RelationalExpression::Filter { input: Box::new(plan), predicate };
    }
    let is_aggregate =
        !group_by.is_empty() || aggregate::projection_has_aggregate(&select.projection);
    plan = if is_aggregate {
        aggregate::lower_aggregate_and_projection(aggregate::AggregateInput {
            sql,
            catalog,
            pre_agg_plan: plan,
            group_by,
            projection: &select.projection,
            select_span,
        })?
    } else {
        let ctx = ProjectionContext { sql, catalog, scopes: &lowered_from.scopes };
        let items = lower_projection(&ctx, &select.projection)?;
        RelationalExpression::Project { input: Box::new(plan), items }
    };
    if is_distinct {
        plan = RelationalExpression::Distinct { input: Box::new(plan) };
    }
    let output_schema = validate_plan(catalog, &plan)
        .map_err(|source| FrontendError::SpannedIr { source, span: select_span })?;
    Ok(LoweredQuery { plan, output_schema })
}

fn reject_unsupported_select_header(
    sql: &str,
    select: &Select,
    select_span: Option<TextSpan>,
) -> Result<(), FrontendError> {
    let Select {
        select_token: _,
        optimizer_hints,
        distinct: _,
        select_modifiers,
        top,
        top_before_distinct,
        projection: _,
        exclude,
        into,
        from: _,
        lateral_views: _,
        prewhere: _,
        selection: _,
        connect_by: _,
        group_by: _,
        cluster_by: _,
        distribute_by: _,
        sort_by: _,
        having: _,
        named_window: _,
        qualify: _,
        window_before_qualify: _,
        value_table_mode,
        flavor,
    } = select;
    match flavor {
        SelectFlavor::Standard => {}
        SelectFlavor::FromFirst | SelectFlavor::FromFirstNoSelect => {
            return Err(unsupported("FROM-first SELECT", select_span));
        }
    }
    if let Some(clause) = exclude {
        return Err(unsupported("SELECT EXCLUDE", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = into {
        return Err(unsupported("SELECT INTO", sql_span(sql, clause.span()).or(select_span)));
    }
    let flags = [
        (!optimizer_hints.is_empty(), "optimizer hints"),
        (select_modifiers.is_some(), "SELECT modifiers"),
        (top.is_some() || *top_before_distinct, "TOP"),
        (value_table_mode.is_some(), "value table mode"),
    ];
    for (present, construct) in flags {
        if present {
            return Err(unsupported(construct, select_span));
        }
    }
    Ok(())
}

fn reject_unsupported_select_tail(
    sql: &str,
    select: &Select,
    select_span: Option<TextSpan>,
) -> Result<(), FrontendError> {
    if let Some(clause) = select.lateral_views.first() {
        return Err(unsupported("LATERAL VIEW", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = &select.prewhere {
        return Err(unsupported("PREWHERE", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = select.connect_by.first() {
        return Err(unsupported("CONNECT BY", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = select.cluster_by.first() {
        return Err(unsupported("CLUSTER BY", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = select.distribute_by.first() {
        return Err(unsupported("DISTRIBUTE BY", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = select.sort_by.first() {
        return Err(unsupported("SORT BY", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = &select.having {
        return Err(unsupported("HAVING", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = select.named_window.first() {
        return Err(unsupported("WINDOW", sql_span(sql, clause.span()).or(select_span)));
    }
    if let Some(clause) = &select.qualify {
        return Err(unsupported("QUALIFY", sql_span(sql, clause.span()).or(select_span)));
    }
    if select.window_before_qualify {
        return Err(unsupported("WINDOW/QUALIFY", select_span));
    }
    Ok(())
}

fn extract_distinct(
    sql: &str,
    distinct: Option<&Distinct>,
    select_span: Option<TextSpan>,
) -> Result<bool, FrontendError> {
    match distinct {
        None => Ok(false),
        Some(Distinct::Distinct) => Ok(true),
        Some(Distinct::All) => Err(unsupported("SELECT ALL", select_span)),
        Some(Distinct::On(exprs)) => {
            let span = exprs.first().and_then(|e| sql_span(sql, e.span())).or(select_span);
            Err(unsupported("SELECT DISTINCT ON", span))
        }
    }
}

fn extract_group_by<'a>(
    sql: &str,
    group_by: &'a GroupByExpr,
    select_span: Option<TextSpan>,
) -> Result<&'a [Expr], FrontendError> {
    let span = sql_span(sql, group_by.span()).or(select_span);
    match group_by {
        GroupByExpr::All(_) => Err(unsupported("GROUP BY ALL", span)),
        GroupByExpr::Expressions(exprs, modifiers) => {
            if !modifiers.is_empty() {
                return Err(unsupported("GROUP BY modifier", span));
            }
            Ok(exprs.as_slice())
        }
    }
}

fn lower_projection(
    ctx: &ProjectionContext<'_>,
    projection: &[SelectItem],
) -> Result<Vec<ProjectionItem>, FrontendError> {
    let mut items = Vec::with_capacity(projection.len());
    for item in projection {
        lower_projection_item(ctx, item, &mut items)?;
    }
    Ok(items)
}

fn lower_projection_item(
    ctx: &ProjectionContext<'_>,
    item: &SelectItem,
    items: &mut Vec<ProjectionItem>,
) -> Result<(), FrontendError> {
    match item {
        SelectItem::UnnamedExpr(expr) => {
            let lowered = expr::lower_scalar_expr(ctx.sql, expr)?;
            let Some(alias) = bare_column_alias(expr) else {
                return Err(FrontendError::MissingAlias {
                    expr: expr.to_string(),
                    span: sql_span(ctx.sql, expr.span()),
                });
            };
            items.push(ProjectionItem { expr: lowered, alias });
            Ok(())
        }
        SelectItem::ExprWithAlias { expr, alias } => {
            let lowered = expr::lower_scalar_expr(ctx.sql, expr)?;
            items.push(ProjectionItem {
                expr: lowered,
                alias: ColumnName::new(normalize_ident(alias)),
            });
            Ok(())
        }
        SelectItem::ExprWithAliases { .. } => {
            Err(unsupported("multi-alias projection", sql_span(ctx.sql, item.span())))
        }
        SelectItem::Wildcard(options) => expand_unqualified_wildcard(ctx, options, items),
        SelectItem::QualifiedWildcard(kind, options) => {
            expand_qualified_wildcard(ctx, kind, options, items)
        }
    }
}

fn expand_unqualified_wildcard(
    ctx: &ProjectionContext<'_>,
    options: &WildcardAdditionalOptions,
    items: &mut Vec<ProjectionItem>,
) -> Result<(), FrontendError> {
    let span = sql_span(ctx.sql, options.span());
    if has_wildcard_options(options) {
        return Err(unsupported("wildcard modifier", span));
    }
    for scope in ctx.scopes {
        push_table_columns(ctx, scope, span, items)?;
    }
    Ok(())
}

fn expand_qualified_wildcard(
    ctx: &ProjectionContext<'_>,
    kind: &SelectItemQualifiedWildcardKind,
    options: &WildcardAdditionalOptions,
    items: &mut Vec<ProjectionItem>,
) -> Result<(), FrontendError> {
    if has_wildcard_options(options) {
        return Err(unsupported("wildcard modifier", sql_span(ctx.sql, options.span())));
    }
    let obj_name = match kind {
        SelectItemQualifiedWildcardKind::ObjectName(name) => name,
        SelectItemQualifiedWildcardKind::Expr(expr) => {
            return Err(unsupported("expression wildcard", sql_span(ctx.sql, expr.span())));
        }
    };
    let ident = single_ident_from_object_name(ctx.sql, obj_name, "multi-part wildcard qualifier")?;
    let qualifier = TableName::new(normalize_ident(ident));
    let span = sql_span(ctx.sql, obj_name.span());
    let Some(scope) = ctx.scopes.iter().find(|entry| entry.scope_name == qualifier) else {
        return Err(FrontendError::SpannedIr { source: IrError::UnknownTable(qualifier), span });
    };
    push_table_columns(ctx, scope, span, items)
}

fn push_table_columns(
    ctx: &ProjectionContext<'_>,
    scope: &TableScope,
    span: Option<TextSpan>,
    items: &mut Vec<ProjectionItem>,
) -> Result<(), FrontendError> {
    let Some(table_schema) = ctx.catalog.table(&scope.table) else {
        return Err(FrontendError::SpannedIr {
            source: IrError::UnknownTable(scope.table.clone()),
            span,
        });
    };
    for col in &table_schema.columns {
        items.push(ProjectionItem {
            expr: ScalarExpression::Column(ColumnRef::qualified(
                scope.scope_name.clone(),
                col.name.clone(),
            )),
            alias: col.name.clone(),
        });
    }
    Ok(())
}

#[must_use]
fn has_wildcard_options(options: &WildcardAdditionalOptions) -> bool {
    let WildcardAdditionalOptions {
        wildcard_token: _,
        opt_ilike,
        opt_exclude,
        opt_except,
        opt_replace,
        opt_rename,
        opt_alias,
    } = options;
    opt_ilike.is_some()
        || opt_exclude.is_some()
        || opt_except.is_some()
        || opt_replace.is_some()
        || opt_rename.is_some()
        || opt_alias.is_some()
}

// PostgreSQL folds unquoted identifiers to ASCII lowercase and preserves quoted identifier case.
#[must_use]
pub(super) fn normalize_ident(ident: &Ident) -> String {
    match ident.quote_style {
        Some(_) => ident.value.clone(),
        None => ident.value.to_ascii_lowercase(),
    }
}

pub(super) fn single_ident_from_object_name<'a>(
    sql: &str,
    name: &'a ObjectName,
    construct: &str,
) -> Result<&'a Ident, FrontendError> {
    let [part] = name.0.as_slice() else {
        return Err(unsupported(construct, sql_span(sql, name.span())));
    };
    match part {
        ObjectNamePart::Identifier(ident) => Ok(ident),
        ObjectNamePart::Function(_) => Err(unsupported(construct, sql_span(sql, name.span()))),
    }
}

pub(super) fn lower_compound_column_ref(
    sql: &str,
    idents: &[Ident],
    expr_span: Span,
) -> Result<ColumnRef, FrontendError> {
    match idents {
        [col] => Ok(ColumnRef::unqualified(ColumnName::new(normalize_ident(col)))),
        [table, col] => Ok(ColumnRef::qualified(
            TableName::new(normalize_ident(table)),
            ColumnName::new(normalize_ident(col)),
        )),
        _ => Err(unsupported(
            "multi-part identifier with more than two parts",
            sql_span(sql, expr_span),
        )),
    }
}

#[must_use]
pub(super) fn bare_column_alias(expr: &Expr) -> Option<ColumnName> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match expr {
        Expr::Identifier(ident) => Some(ColumnName::new(normalize_ident(ident))),
        Expr::CompoundIdentifier(idents) => match idents.as_slice() {
            [col] | [_, col] => Some(ColumnName::new(normalize_ident(col))),
            _ => None,
        },
        _ => None,
    }
}

#[must_use]
pub(super) fn sql_span(sql: &str, span: Span) -> Option<TextSpan> {
    from_sqlparser_span(sql, span)
}

#[must_use]
pub(super) fn unsupported(construct: impl Into<String>, span: Option<TextSpan>) -> FrontendError {
    FrontendError::UnsupportedConstruct { construct: construct.into(), span }
}
