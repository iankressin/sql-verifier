mod aggregate;
mod expr;
mod from;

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

use crate::directives::parse_sql_directives;
use crate::error::{ErrorSource, FrontendError};
use crate::schema::SchemaSpec;
use crate::span::{TextSpan, from_sqlparser_span};

use self::aggregate::GroupScope;
use self::expr::{ExprScope, RowScope, column_ref, lower_expr};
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

/// Parses and lowers a single SQL `SELECT` statement into a validated relational IR plan.
///
/// # Errors
/// Returns [`FrontendError`] if the SQL fails to parse, is not exactly one supported `SELECT`
/// statement, omits a required column alias, or fails IR plan validation.
pub fn parse_and_lower_sql(sql: &str, catalog: &Catalog) -> Result<LoweredQuery, FrontendError> {
    let statements = Parser::parse_sql(&PostgreSqlDialect {}, sql)
        .map_err(|err| FrontendError::SqlParse { message: err.to_string(), span: None })?;
    match statements.as_slice() {
        [] => Err(FrontendError::EmptyQuery),
        [Statement::Query(query)] => lower_query(sql, catalog, query),
        [other] => Err(unsupported("non-SELECT statement", sql_span(sql, other.span()))),
        [_, second, ..] => Err(FrontendError::MultipleStatements {
            count: statements.len(),
            span: sql_span(sql, second.span()),
        }),
    }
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
    let LoweredQuery { plan, output_schema } = parse_and_lower_sql(sql, &schema.catalog)?;

    let mut spec = VerificationSpec {
        catalog: schema.catalog.clone(),
        axioms: schema.axioms.clone(),
        laws: Vec::new(),
        max_bound,
    };
    validate_spec(&spec, &output_schema).map_err(FrontendError::SchemaIr)?;
    for spanned_law in &directives.laws {
        let single_law_spec = VerificationSpec {
            catalog: schema.catalog.clone(),
            axioms: Vec::new(),
            laws: vec![spanned_law.law.clone()],
            max_bound,
        };
        validate_spec(&single_law_spec, &output_schema)
            .map_err(|source| FrontendError::SpannedIr { source, span: Some(spanned_law.span) })?;
    }
    spec.laws = directives.laws.into_iter().map(|spanned| spanned.law).collect();
    validate_spec(&spec, &output_schema)
        .map_err(|source| FrontendError::SpannedIr { source, span: None })?;
    Ok(PreparedQuery { plan, output_schema, spec })
}

fn resolve_max_bound(
    cli_bound_override: Option<usize>,
    directive_bound: Option<(usize, TextSpan)>,
    schema_default_bound: usize,
) -> Result<usize, FrontendError> {
    let (max_bound, source, span) = match (cli_bound_override, directive_bound) {
        (Some(bound), _) => (bound, ErrorSource::Query, None),
        (None, Some((bound, span))) => (bound, ErrorSource::Query, Some(span)),
        (None, None) => (schema_default_bound, ErrorSource::Schema, None),
    };
    if max_bound == 0 {
        return Err(FrontendError::InvalidBound { max_bound: 0, source, span });
    }
    Ok(max_bound)
}

fn lower_query(sql: &str, catalog: &Catalog, query: &Query) -> Result<LoweredQuery, FrontendError> {
    reject_query_clauses(sql, query)?;
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    let construct = match query.body.as_ref() {
        SetExpr::Select(select) => return lower_select(sql, catalog, select),
        SetExpr::Query(_) => "parenthesized query",
        SetExpr::SetOperation { .. } => "set operation (UNION/INTERSECT/EXCEPT)",
        SetExpr::Values(_) => "VALUES query",
        _ => "unsupported query body",
    };
    Err(unsupported(construct, sql_span(sql, query.body.span())))
}

fn reject_query_clauses(sql: &str, query: &Query) -> Result<(), FrontendError> {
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
    let first_setting =
        settings.as_ref().map(|list| list.first().map_or(Span::empty(), Spanned::span));
    let clauses = [
        (with.as_ref().map(Spanned::span), "WITH (CTE)"),
        (order_by.as_ref().map(Spanned::span), "ORDER BY"),
        (limit_clause.as_ref().map(Spanned::span), "LIMIT/OFFSET"),
        (fetch.as_ref().map(Spanned::span), "FETCH"),
        (unspanned(!locks.is_empty()), "locking clause"),
        (unspanned(for_clause.is_some()), "FOR clause"),
        (first_setting, "SETTINGS"),
        (unspanned(format_clause.is_some()), "FORMAT"),
        (unspanned(!pipe_operators.is_empty()), "pipe operator"),
    ];
    reject_first_present(sql, sql_span(sql, query.span()), clauses)
}

fn lower_select(
    sql: &str,
    catalog: &Catalog,
    select: &Select,
) -> Result<LoweredQuery, FrontendError> {
    let select_span = sql_span(sql, select.span());
    reject_select_clauses(sql, select, select_span)?;
    let is_distinct = is_distinct(sql, select.distinct.as_ref(), select_span)?;
    let group_by = group_by_exprs(sql, &select.group_by, select_span)?;

    // SQL logical evaluation order: FROM/JOIN -> WHERE -> GROUP BY/aggregate -> SELECT -> DISTINCT.
    let (mut input, tables) = from::lower_from(sql, &select.from, select_span)?;
    if let Some(predicate) = &select.selection {
        let predicate = lower_expr(sql, predicate, &mut RowScope)?;
        input = RelationalExpression::Filter { input: Box::new(input), predicate };
    }
    let projection = &select.projection;
    let (input, items) = if !group_by.is_empty() || aggregate::projection_has_aggregate(projection)
    {
        let mut scope = GroupScope::new(sql, catalog, &input, group_by, select_span)?;
        let items = lower_projection(sql, projection, &mut scope, |item, _, _| {
            Err(unsupported("wildcard in aggregate query", sql_span(sql, item.span())))
        })?;
        (scope.into_aggregate(input), items)
    } else {
        let items = lower_projection(sql, projection, &mut RowScope, |_, options, qualifier| {
            expand_wildcard(sql, catalog, &tables, options, qualifier)
        })?;
        (input, items)
    };
    let mut plan = RelationalExpression::Project { input: Box::new(input), items };
    if is_distinct {
        plan = RelationalExpression::Distinct { input: Box::new(plan) };
    }
    let output_schema = validate_plan(catalog, &plan)
        .map_err(|source| FrontendError::SpannedIr { source, span: select_span })?;
    Ok(LoweredQuery { plan, output_schema })
}

fn reject_select_clauses(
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
        lateral_views,
        prewhere,
        selection: _,
        connect_by,
        group_by: _,
        cluster_by,
        distribute_by,
        sort_by,
        having,
        named_window,
        qualify,
        window_before_qualify,
        value_table_mode,
        flavor,
    } = select;
    let from_first = match flavor {
        SelectFlavor::Standard => false,
        SelectFlavor::FromFirst | SelectFlavor::FromFirstNoSelect => true,
    };
    let clauses = [
        (unspanned(from_first), "FROM-first SELECT"),
        (exclude.as_ref().map(Spanned::span), "SELECT EXCLUDE"),
        (into.as_ref().map(Spanned::span), "SELECT INTO"),
        (unspanned(!optimizer_hints.is_empty()), "optimizer hints"),
        (unspanned(select_modifiers.is_some()), "SELECT modifiers"),
        (unspanned(top.is_some() || *top_before_distinct), "TOP"),
        (unspanned(value_table_mode.is_some()), "value table mode"),
        (lateral_views.first().map(Spanned::span), "LATERAL VIEW"),
        (prewhere.as_ref().map(Spanned::span), "PREWHERE"),
        (connect_by.first().map(Spanned::span), "CONNECT BY"),
        (cluster_by.first().map(Spanned::span), "CLUSTER BY"),
        (distribute_by.first().map(Spanned::span), "DISTRIBUTE BY"),
        (sort_by.first().map(Spanned::span), "SORT BY"),
        (having.as_ref().map(Spanned::span), "HAVING"),
        (named_window.first().map(Spanned::span), "WINDOW"),
        (qualify.as_ref().map(Spanned::span), "QUALIFY"),
        (unspanned(*window_before_qualify), "WINDOW/QUALIFY"),
    ];
    reject_first_present(sql, select_span, clauses)
}

fn is_distinct(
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

fn group_by_exprs<'a>(
    sql: &str,
    group_by: &'a GroupByExpr,
    select_span: Option<TextSpan>,
) -> Result<&'a [Expr], FrontendError> {
    let span = sql_span(sql, group_by.span()).or(select_span);
    match group_by {
        GroupByExpr::All(_) => Err(unsupported("GROUP BY ALL", span)),
        GroupByExpr::Expressions(_, modifiers) if !modifiers.is_empty() => {
            Err(unsupported("GROUP BY modifier", span))
        }
        GroupByExpr::Expressions(exprs, _) => Ok(exprs),
    }
}

fn lower_projection(
    sql: &str,
    projection: &[SelectItem],
    scope: &mut impl ExprScope,
    lower_wildcard: impl Fn(
        &SelectItem,
        &WildcardAdditionalOptions,
        Option<&SelectItemQualifiedWildcardKind>,
    ) -> Result<Vec<ProjectionItem>, FrontendError>,
) -> Result<Vec<ProjectionItem>, FrontendError> {
    let mut items = Vec::with_capacity(projection.len());
    for item in projection {
        match item {
            SelectItem::UnnamedExpr(expr) => {
                let lowered = lower_expr(sql, expr, scope)?;
                items.push(ProjectionItem { expr: lowered, alias: bare_column_alias(sql, expr)? });
            }
            SelectItem::ExprWithAlias { expr, alias } => {
                let alias = ColumnName::new(normalize_ident(alias));
                let lowered = if let Expr::Function(func) = expr {
                    scope.function(func, sql_span(sql, expr.span()), Some(&alias))?
                } else {
                    lower_expr(sql, expr, scope)?
                };
                items.push(ProjectionItem { expr: lowered, alias });
            }
            SelectItem::ExprWithAliases { .. } => {
                return Err(unsupported("multi-alias projection", sql_span(sql, item.span())));
            }
            SelectItem::Wildcard(options) => items.extend(lower_wildcard(item, options, None)?),
            SelectItem::QualifiedWildcard(kind, options) => {
                items.extend(lower_wildcard(item, options, Some(kind))?);
            }
        }
    }
    Ok(items)
}

fn bare_column_alias(sql: &str, expr: &Expr) -> Result<ColumnName, FrontendError> {
    match column_ref(sql, expr)? {
        Some(col_ref) => Ok(col_ref.column),
        None => Err(FrontendError::MissingAlias {
            expr: expr.to_string(),
            span: sql_span(sql, expr.span()),
        }),
    }
}

fn expand_wildcard(
    sql: &str,
    catalog: &Catalog,
    tables: &[TableScope],
    options: &WildcardAdditionalOptions,
    qualifier: Option<&SelectItemQualifiedWildcardKind>,
) -> Result<Vec<ProjectionItem>, FrontendError> {
    let options_span = sql_span(sql, options.span());
    if has_wildcard_options(options) {
        return Err(unsupported("wildcard modifier", options_span));
    }
    let (tables, span) = match qualifier {
        None => (tables, options_span),
        Some(SelectItemQualifiedWildcardKind::ObjectName(name)) => (
            std::slice::from_ref(qualified_wildcard_table(sql, tables, name)?),
            sql_span(sql, name.span()),
        ),
        Some(SelectItemQualifiedWildcardKind::Expr(expr)) => {
            return Err(unsupported("expression wildcard", sql_span(sql, expr.span())));
        }
    };
    let mut items = Vec::new();
    for table in tables {
        let Some(schema) = catalog.table(&table.table) else {
            return Err(FrontendError::SpannedIr {
                source: IrError::UnknownTable(table.table.clone()),
                span,
            });
        };
        items.extend(schema.columns.iter().map(|column| ProjectionItem {
            expr: ScalarExpression::Column(ColumnRef::qualified(
                table.scope_name.clone(),
                column.name.clone(),
            )),
            alias: column.name.clone(),
        }));
    }
    Ok(items)
}

fn qualified_wildcard_table<'t>(
    sql: &str,
    tables: &'t [TableScope],
    name: &ObjectName,
) -> Result<&'t TableScope, FrontendError> {
    let ident = single_ident_from_object_name(sql, name, "multi-part wildcard qualifier")?;
    let qualifier = TableName::new(normalize_ident(ident));
    match tables.iter().find(|table| table.scope_name == qualifier) {
        Some(table) => Ok(table),
        None => Err(FrontendError::SpannedIr {
            source: IrError::UnknownTable(qualifier),
            span: sql_span(sql, name.span()),
        }),
    }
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

/// Marks a present clause that has no source span of its own; it is reported at the enclosing
/// span passed to [`reject_first_present`].
fn unspanned(present: bool) -> Option<Span> {
    present.then(Span::empty)
}

/// Rejects the first clause that is present (`Some`), reporting it at its own span or, when that
/// span is unavailable, at `enclosing_span`.
fn reject_first_present<'c>(
    sql: &str,
    enclosing_span: Option<TextSpan>,
    clauses: impl IntoIterator<Item = (Option<Span>, &'c str)>,
) -> Result<(), FrontendError> {
    let first_present = clauses.into_iter().find_map(|(span, construct)| Some((span?, construct)));
    match first_present {
        Some((span, construct)) => {
            Err(unsupported(construct, sql_span(sql, span).or(enclosing_span)))
        }
        None => Ok(()),
    }
}

// PostgreSQL folds unquoted identifiers to ASCII lowercase and preserves quoted identifier case.
#[must_use]
fn normalize_ident(ident: &Ident) -> String {
    match ident.quote_style {
        Some(_) => ident.value.clone(),
        None => ident.value.to_ascii_lowercase(),
    }
}

fn single_ident_from_object_name<'a>(
    sql: &str,
    name: &'a ObjectName,
    construct: &str,
) -> Result<&'a Ident, FrontendError> {
    match name.0.as_slice() {
        [ObjectNamePart::Identifier(ident)] => Ok(ident),
        _ => Err(unsupported(construct, sql_span(sql, name.span()))),
    }
}

#[must_use]
fn sql_span(sql: &str, span: Span) -> Option<TextSpan> {
    from_sqlparser_span(sql, span)
}

#[must_use]
fn unsupported(construct: impl Into<String>, span: Option<TextSpan>) -> FrontendError {
    FrontendError::UnsupportedConstruct { construct: construct.into(), span }
}
