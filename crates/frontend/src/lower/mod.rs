mod expr;

use sqlparser::ast::{
    Distinct, Expr, GroupByExpr, Ident, Join, JoinConstraint, JoinOperator, ObjectName,
    ObjectNamePart, Query, Select, SelectFlavor, SelectItem, SelectItemQualifiedWildcardKind,
    SetExpr, Spanned, Statement, TableAlias, TableFactor, TableWithJoins,
    WildcardAdditionalOptions,
};
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::Span;
use sqlws_ir::{
    Catalog, ColumnName, ColumnRef, IrError, JoinKind, OutputSchema, ProjectionItem,
    RelationalExpression, ScalarExpression, TableName, VerificationBound, VerificationSpec,
    validate_axiom, validate_catalog, validate_law, validate_plan,
};

use crate::directives::{SpannedLaw, parse_sql_directives};
use crate::error::{ErrorSource, FrontendError};
use crate::schema::SchemaSpec;
use crate::span::{TextSpan, from_sqlparser_span};

use self::expr::{
    GroupScope, Scope, column_ref, lower_aliased_expr, lower_expr, projection_has_aggregate,
};

type Result<T, E = FrontendError> = std::result::Result<T, E>;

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
        [other] => Err(unsupported("non-SELECT statement", from_sqlparser_span(sql, other.span()))),
        [_, second, ..] => Err(FrontendError::MultipleStatements {
            count: statements.len(),
            span: from_sqlparser_span(sql, second.span()),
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
    let (max_bound, source, span) = match (cli_bound_override, directives.bound_override) {
        (Some(bound), _) => (bound, ErrorSource::Query, None),
        (None, Some((bound, span))) => (bound, ErrorSource::Query, Some(span)),
        (None, None) => (schema.default_max_bound, ErrorSource::Schema, None),
    };
    let max_bound = VerificationBound::new(max_bound).ok_or(FrontendError::InvalidBound {
        max_bound,
        source,
        span,
    })?;
    let LoweredQuery { plan, output_schema } = parse_and_lower_sql(sql, &schema.catalog)?;
    validate_catalog(&schema.catalog).map_err(FrontendError::SchemaIr)?;
    for axiom in &schema.axioms {
        validate_axiom(&schema.catalog, axiom).map_err(FrontendError::SchemaIr)?;
    }
    for SpannedLaw { law, span } in &directives.laws {
        validate_law(&schema.catalog, &output_schema, law)
            .map_err(|source| ir_error(source, Some(*span)))?;
    }
    let laws = directives.laws.into_iter().map(|spanned| spanned.law).collect();
    let spec = VerificationSpec {
        catalog: schema.catalog.clone(),
        axioms: schema.axioms.clone(),
        laws,
        max_bound,
    };
    Ok(PreparedQuery { plan, output_schema, spec })
}

fn lower_query(sql: &str, catalog: &Catalog, query: &Query) -> Result<LoweredQuery> {
    let Query {
        with,
        body,
        order_by,
        limit_clause,
        fetch,
        locks,
        for_clause,
        settings,
        format_clause,
        pipe_operators,
    } = query;
    let settings_span = match settings.as_deref() {
        None => ClauseSpan::Absent,
        Some([]) => ClauseSpan::Enclosing,
        Some([first, ..]) => ClauseSpan::Own(first.span()),
    };
    let clauses = [
        (ClauseSpan::of(with.as_ref()), "WITH (CTE)"),
        (ClauseSpan::of(order_by.as_ref()), "ORDER BY"),
        (ClauseSpan::of(limit_clause.as_ref()), "LIMIT/OFFSET"),
        (ClauseSpan::of(fetch.as_ref()), "FETCH"),
        (ClauseSpan::enclosing_if(!locks.is_empty()), "locking clause"),
        (ClauseSpan::enclosing_if(for_clause.is_some()), "FOR clause"),
        (settings_span, "SETTINGS"),
        (ClauseSpan::enclosing_if(format_clause.is_some()), "FORMAT"),
        (ClauseSpan::enclosing_if(!pipe_operators.is_empty()), "pipe operator"),
    ];
    reject_first_present(sql, from_sqlparser_span(sql, query.span()), clauses)?;
    #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
    let construct = match body.as_ref() {
        SetExpr::Select(select) => return lower_select(sql, catalog, select),
        SetExpr::Query(_) => "parenthesized query",
        SetExpr::SetOperation { .. } => "set operation (UNION/INTERSECT/EXCEPT)",
        SetExpr::Values(_) => "VALUES query",
        _ => "unsupported query body",
    };
    Err(unsupported(construct, from_sqlparser_span(sql, body.span())))
}

fn lower_select(sql: &str, catalog: &Catalog, select: &Select) -> Result<LoweredQuery> {
    let select_span = from_sqlparser_span(sql, select.span());
    reject_select_clauses(sql, select, select_span)?;
    let select_distinct = is_distinct(sql, select.distinct.as_ref(), select_span)?;
    let group_by = group_by_exprs(sql, &select.group_by, select_span)?;

    // SQL logical evaluation order: FROM/JOIN -> WHERE -> GROUP BY/aggregate -> SELECT -> DISTINCT.
    let (mut input, tables) = lower_from(sql, &select.from, select_span)?;
    if let Some(predicate) = &select.selection {
        let predicate = lower_expr(sql, predicate, &mut Scope::Rows)?;
        input = RelationalExpression::Filter { input: Box::new(input), predicate };
    }
    let mut scope = if !group_by.is_empty() || projection_has_aggregate(&select.projection) {
        Scope::Groups(GroupScope::new(sql, catalog, &input, group_by, select_span)?)
    } else {
        Scope::Rows
    };
    let projection = ProjectionContext { sql, catalog, tables: &tables };
    let items = projection.lower(&select.projection, &mut scope)?;
    let input = match scope {
        Scope::Rows => input,
        Scope::Groups(groups) => groups.into_aggregate(input),
    };
    let mut plan = RelationalExpression::Project { input: Box::new(input), items };
    if select_distinct {
        plan = RelationalExpression::Distinct { input: Box::new(plan) };
    }
    let output_schema =
        validate_plan(catalog, &plan).map_err(|source| ir_error(source, select_span))?;
    Ok(LoweredQuery { plan, output_schema })
}

fn reject_select_clauses(sql: &str, select: &Select, select_span: Option<TextSpan>) -> Result<()> {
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
        (ClauseSpan::enclosing_if(from_first), "FROM-first SELECT"),
        (ClauseSpan::of(exclude.as_ref()), "SELECT EXCLUDE"),
        (ClauseSpan::of(into.as_ref()), "SELECT INTO"),
        (ClauseSpan::enclosing_if(!optimizer_hints.is_empty()), "optimizer hints"),
        (ClauseSpan::enclosing_if(select_modifiers.is_some()), "SELECT modifiers"),
        (ClauseSpan::enclosing_if(top.is_some() || *top_before_distinct), "TOP"),
        (ClauseSpan::enclosing_if(value_table_mode.is_some()), "value table mode"),
        (ClauseSpan::of(lateral_views.first()), "LATERAL VIEW"),
        (ClauseSpan::of(prewhere.as_ref()), "PREWHERE"),
        (ClauseSpan::of(connect_by.first()), "CONNECT BY"),
        (ClauseSpan::of(cluster_by.first()), "CLUSTER BY"),
        (ClauseSpan::of(distribute_by.first()), "DISTRIBUTE BY"),
        (ClauseSpan::of(sort_by.first()), "SORT BY"),
        (ClauseSpan::of(having.as_ref()), "HAVING"),
        (ClauseSpan::of(named_window.first()), "WINDOW"),
        (ClauseSpan::of(qualify.as_ref()), "QUALIFY"),
        (ClauseSpan::enclosing_if(*window_before_qualify), "WINDOW/QUALIFY"),
    ];
    reject_first_present(sql, select_span, clauses)
}

fn is_distinct(
    sql: &str,
    distinct: Option<&Distinct>,
    select_span: Option<TextSpan>,
) -> Result<bool> {
    match distinct {
        None => Ok(false),
        Some(Distinct::Distinct) => Ok(true),
        Some(Distinct::All) => Err(unsupported("SELECT ALL", select_span)),
        Some(Distinct::On(exprs)) => {
            let span =
                exprs.first().and_then(|e| from_sqlparser_span(sql, e.span())).or(select_span);
            Err(unsupported("SELECT DISTINCT ON", span))
        }
    }
}

fn group_by_exprs<'g>(
    sql: &str,
    group_by: &'g GroupByExpr,
    select_span: Option<TextSpan>,
) -> Result<&'g [Expr]> {
    let span = from_sqlparser_span(sql, group_by.span()).or(select_span);
    match group_by {
        GroupByExpr::All(_) => Err(unsupported("GROUP BY ALL", span)),
        GroupByExpr::Expressions(_, modifiers) if !modifiers.is_empty() => {
            Err(unsupported("GROUP BY modifier", span))
        }
        GroupByExpr::Expressions(exprs, _) => Ok(exprs),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TableScope {
    scope_name: TableName,
    table: TableName,
}

fn lower_from(
    sql: &str,
    from: &[TableWithJoins],
    select_span: Option<TextSpan>,
) -> Result<(RelationalExpression, Vec<TableScope>)> {
    let table_with_joins = match from {
        [] => return Err(unsupported("SELECT without FROM", select_span)),
        [single] => single,
        [_, second, ..] => {
            return Err(unsupported(
                "comma-separated FROM (implicit cross join)",
                from_sqlparser_span(sql, second.span()),
            ));
        }
    };
    let (mut plan, first_scope, _) = lower_table_factor(sql, &table_with_joins.relation)?;
    let mut scopes = vec![first_scope];
    for join in &table_with_joins.joins {
        let (kind, on_expr) = join_kind_and_on(sql, join)?;
        let (right, right_scope, scope_span) = lower_table_factor(sql, &join.relation)?;
        if scopes.iter().any(|scope| scope.scope_name == right_scope.scope_name) {
            let source = IrError::DuplicateTableScope(right_scope.scope_name);
            return Err(ir_error(source, scope_span));
        }
        let on = lower_expr(sql, on_expr, &mut Scope::Rows)?;
        scopes.push(right_scope);
        plan =
            RelationalExpression::Join { kind, left: Box::new(plan), right: Box::new(right), on };
    }
    Ok((plan, scopes))
}

fn join_kind_and_on<'a>(sql: &str, join: &'a Join) -> Result<(JoinKind, &'a Expr)> {
    let join_span = from_sqlparser_span(sql, join.span());
    if join.global {
        return Err(unsupported("GLOBAL JOIN", join_span));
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
            return Err(unsupported(
                "unsupported JOIN type (only INNER JOIN and LEFT JOIN are supported)",
                from_sqlparser_span(sql, join.join_operator.span()).or(join_span),
            ));
        }
    };
    let constraint_span = from_sqlparser_span(sql, constraint.span()).or(join_span);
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
) -> Result<(RelationalExpression, TableScope, Option<TextSpan>)> {
    let factor_span = from_sqlparser_span(sql, factor.span());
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
    let clauses = [
        (ClauseSpan::enclosing_if(args.is_some()), "table-valued function"),
        (ClauseSpan::enclosing_if(!with_hints.is_empty()), "table hints"),
        (ClauseSpan::enclosing_if(version.is_some()), "table version"),
        (ClauseSpan::enclosing_if(*with_ordinality), "WITH ORDINALITY"),
        (ClauseSpan::enclosing_if(!partitions.is_empty()), "table partitions"),
        (ClauseSpan::enclosing_if(json_path.is_some()), "table JSON path"),
        (ClauseSpan::enclosing_if(sample.is_some()), "TABLESAMPLE"),
        (ClauseSpan::enclosing_if(!index_directives.is_empty()), "index directives"),
        (ClauseSpan::enclosing_if(inheritance.is_some()), "table inheritance modifier"),
    ];
    reject_first_present(sql, factor_span, clauses)?;

    let table_ident = single_ident_from_object_name(sql, name, "multi-part table name")?;
    let table = TableName::new(normalize_ident(table_ident));
    let (alias_name, scope_name, scope_span) = match alias {
        Some(table_alias) => {
            let (alias_name, alias_span) = lower_table_alias(sql, table_alias)?;
            (Some(alias_name.clone()), alias_name, alias_span)
        }
        None => (None, table.clone(), from_sqlparser_span(sql, table_ident.span)),
    };
    let plan = RelationalExpression::Scan { table: table.clone(), alias: alias_name };
    Ok((plan, TableScope { scope_name, table }, scope_span))
}

fn lower_table_alias(sql: &str, table_alias: &TableAlias) -> Result<(TableName, Option<TextSpan>)> {
    let TableAlias { explicit: _, name, columns, at } = table_alias;
    let clauses = [
        (ClauseSpan::enclosing_if(!columns.is_empty()), "table column aliases"),
        (ClauseSpan::enclosing_if(at.is_some()), "table AT alias"),
    ];
    reject_first_present(sql, from_sqlparser_span(sql, table_alias.span()), clauses)?;
    Ok((TableName::new(normalize_ident(name)), from_sqlparser_span(sql, name.span)))
}

#[derive(Debug)]
struct ProjectionContext<'a> {
    sql: &'a str,
    catalog: &'a Catalog,
    tables: &'a [TableScope],
}

impl ProjectionContext<'_> {
    fn lower(&self, projection: &[SelectItem], scope: &mut Scope) -> Result<Vec<ProjectionItem>> {
        let sql = self.sql;
        let mut items = Vec::with_capacity(projection.len());
        for item in projection {
            match item {
                SelectItem::UnnamedExpr(expr) => {
                    let lowered = lower_expr(sql, expr, scope)?;
                    let alias = bare_column_alias(sql, expr)?;
                    items.push(ProjectionItem { expr: lowered, alias });
                }
                SelectItem::ExprWithAlias { expr, alias } => {
                    let alias = ColumnName::new(normalize_ident(alias));
                    let lowered = lower_aliased_expr(sql, expr, &alias, scope)?;
                    items.push(ProjectionItem { expr: lowered, alias });
                }
                SelectItem::ExprWithAliases { .. } => {
                    return Err(unsupported(
                        "multi-alias projection",
                        from_sqlparser_span(sql, item.span()),
                    ));
                }
                SelectItem::Wildcard(options) => {
                    items.extend(self.lower_wildcard(scope, item, options, None)?);
                }
                SelectItem::QualifiedWildcard(kind, options) => {
                    items.extend(self.lower_wildcard(scope, item, options, Some(kind))?);
                }
            }
        }
        Ok(items)
    }

    fn lower_wildcard(
        &self,
        scope: &Scope,
        item: &SelectItem,
        options: &WildcardAdditionalOptions,
        qualifier: Option<&SelectItemQualifiedWildcardKind>,
    ) -> Result<Vec<ProjectionItem>> {
        if let Scope::Groups(_) = scope {
            let span = from_sqlparser_span(self.sql, item.span());
            return Err(unsupported("wildcard in aggregate query", span));
        }
        let options_span = from_sqlparser_span(self.sql, options.span());
        if has_wildcard_modifier(options) {
            return Err(unsupported("wildcard modifier", options_span));
        }
        let (tables, span) = match qualifier {
            None => (self.tables, options_span),
            Some(SelectItemQualifiedWildcardKind::ObjectName(name)) => {
                let qualified_table = self.qualified_table(name)?;
                (std::slice::from_ref(qualified_table), from_sqlparser_span(self.sql, name.span()))
            }
            Some(SelectItemQualifiedWildcardKind::Expr(expr)) => {
                return Err(unsupported(
                    "expression wildcard",
                    from_sqlparser_span(self.sql, expr.span()),
                ));
            }
        };
        let mut items = Vec::new();
        for table in tables {
            let Some(schema) = self.catalog.table(&table.table) else {
                return Err(ir_error(IrError::UnknownTable(table.table.clone()), span));
            };
            items.extend(schema.columns.iter().map(|column| {
                let col_ref = ColumnRef::qualified(table.scope_name.clone(), column.name.clone());
                ProjectionItem {
                    expr: ScalarExpression::Column(col_ref),
                    alias: column.name.clone(),
                }
            }));
        }
        Ok(items)
    }

    fn qualified_table(&self, name: &ObjectName) -> Result<&TableScope> {
        let ident = single_ident_from_object_name(self.sql, name, "multi-part wildcard qualifier")?;
        let qualifier = TableName::new(normalize_ident(ident));
        let span = from_sqlparser_span(self.sql, name.span());
        let table = self.tables.iter().find(|table| table.scope_name == qualifier);
        table.ok_or_else(|| ir_error(IrError::UnknownTable(qualifier), span))
    }
}

fn has_wildcard_modifier(options: &WildcardAdditionalOptions) -> bool {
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

fn bare_column_alias(sql: &str, expr: &Expr) -> Result<ColumnName> {
    match column_ref(sql, expr)? {
        Some(col_ref) => Ok(col_ref.column),
        None => Err(FrontendError::MissingAlias {
            expr: expr.to_string(),
            span: from_sqlparser_span(sql, expr.span()),
        }),
    }
}

#[derive(Clone, Copy, Debug)]
enum ClauseSpan {
    Absent,
    Own(Span),
    Enclosing,
}

impl ClauseSpan {
    fn of(clause: Option<&impl Spanned>) -> Self {
        clause.map_or(Self::Absent, |clause| Self::Own(clause.span()))
    }

    fn enclosing_if(present: bool) -> Self {
        if present { Self::Enclosing } else { Self::Absent }
    }
}

fn reject_first_present<'c>(
    sql: &str,
    enclosing_span: Option<TextSpan>,
    clauses: impl IntoIterator<Item = (ClauseSpan, &'c str)>,
) -> Result<()> {
    for (clause_span, construct) in clauses {
        let span = match clause_span {
            ClauseSpan::Absent => continue,
            ClauseSpan::Own(span) => from_sqlparser_span(sql, span).or(enclosing_span),
            ClauseSpan::Enclosing => enclosing_span,
        };
        return Err(unsupported(construct, span));
    }
    Ok(())
}

// PostgreSQL folds unquoted identifiers to ASCII lowercase and preserves quoted identifier case.
fn normalize_ident(ident: &Ident) -> String {
    match ident.quote_style {
        Some(_) => ident.value.clone(),
        None => ident.value.to_ascii_lowercase(),
    }
}

fn single_ident_from_object_name<'n>(
    sql: &str,
    name: &'n ObjectName,
    construct: &str,
) -> Result<&'n Ident> {
    match name.0.as_slice() {
        [ObjectNamePart::Identifier(ident)] => Ok(ident),
        _ => Err(unsupported(construct, from_sqlparser_span(sql, name.span()))),
    }
}

fn unsupported(construct: impl Into<String>, span: Option<TextSpan>) -> FrontendError {
    FrontendError::UnsupportedConstruct { construct: construct.into(), span }
}

fn ir_error(source: IrError, span: Option<TextSpan>) -> FrontendError {
    FrontendError::SpannedIr { source, span }
}
