use std::collections::BTreeSet;

use sqlws_ir::{
    AggOp, AggregateExpression, BinaryOp, CivilDate, ColumnRef, Date, JoinKind, Literal,
    ProjectionItem, RelationName, RelationalExpression, ScalarExpression, TableName, Timestamp,
    UnaryOp,
};

use crate::oracle::{quote_ident, quote_table, sql_type_name};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SelectDistinct {
    All,
    Distinct,
}

impl SelectDistinct {
    fn keyword(self) -> &'static str {
        match self {
            Self::All => "SELECT",
            Self::Distinct => "SELECT DISTINCT",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ColumnScope {
    Qualified,
    Unqualified,
}

#[derive(Clone, Copy)]
enum SelectList<'a> {
    Star,
    Projection(&'a [ProjectionItem]),
    Aggregate { group_by: &'a [ColumnRef], aggregates: &'a [AggregateExpression] },
}

struct SqlRenderer<'a> {
    next_subquery: usize,
    reserved_aliases: BTreeSet<&'a str>,
}

#[must_use]
pub(crate) fn render_sql(plan: &RelationalExpression) -> String {
    let mut reserved_aliases = BTreeSet::new();
    collect_exposed_aliases(plan, &mut reserved_aliases);
    let mut renderer = SqlRenderer { next_subquery: 0, reserved_aliases };
    renderer.render_query(plan, SelectDistinct::All)
}

fn collect_exposed_aliases<'a>(plan: &'a RelationalExpression, aliases: &mut BTreeSet<&'a str>) {
    match plan {
        RelationalExpression::Scan { table, alias } => {
            aliases.insert(alias.as_ref().unwrap_or_else(|| table.name()).as_str());
        }
        RelationalExpression::Filter { input, .. }
        | RelationalExpression::Project { input, .. }
        | RelationalExpression::Aggregate { input, .. }
        | RelationalExpression::Distinct { input } => collect_exposed_aliases(input, aliases),
        RelationalExpression::Join { left, right, .. } => {
            collect_exposed_aliases(left, aliases);
            collect_exposed_aliases(right, aliases);
        }
        RelationalExpression::Rename { input, alias } => {
            aliases.insert(alias.as_str());
            collect_exposed_aliases(input, aliases);
        }
    }
}

impl SqlRenderer<'_> {
    fn next_subquery_alias(&mut self) -> String {
        loop {
            let candidate = format!("__sub{}", self.next_subquery);
            self.next_subquery += 1;
            if !self.reserved_aliases.contains(candidate.as_str()) {
                return candidate;
            }
        }
    }

    fn render_query(&mut self, plan: &RelationalExpression, distinct: SelectDistinct) -> String {
        match plan {
            RelationalExpression::Distinct { input } => {
                self.render_query(input, SelectDistinct::Distinct)
            }
            RelationalExpression::Project { input, items } => {
                self.render_select(input, SelectList::Projection(items), distinct)
            }
            RelationalExpression::Aggregate { input, group_by, aggregates } => {
                self.render_select(input, SelectList::Aggregate { group_by, aggregates }, distinct)
            }
            RelationalExpression::Filter { .. }
            | RelationalExpression::Scan { .. }
            | RelationalExpression::Join { .. }
            | RelationalExpression::Rename { .. } => {
                self.render_select(plan, SelectList::Star, distinct)
            }
        }
    }

    fn render_select(
        &mut self,
        source: &RelationalExpression,
        select_list: SelectList<'_>,
        distinct: SelectDistinct,
    ) -> String {
        let (base, predicates) = collect_filters(source);
        let scope = column_scope_for_source(base);
        let projection = match select_list {
            SelectList::Star => String::from("*"),
            SelectList::Projection(items) => render_projection_items(items, scope),
            SelectList::Aggregate { group_by, aggregates } => {
                render_aggregate_select_list(group_by, aggregates, scope)
            }
        };
        let from_sql = self.render_from_source(base);
        let where_sql = render_where_clause(&predicates, scope);
        let group_by_sql = match select_list {
            SelectList::Aggregate { group_by, .. } => render_group_by_clause(group_by, scope),
            SelectList::Star | SelectList::Projection(_) => String::new(),
        };
        format!("{} {projection} FROM {from_sql}{where_sql}{group_by_sql}", distinct.keyword())
    }

    fn render_from_source(&mut self, source: &RelationalExpression) -> String {
        match source {
            RelationalExpression::Scan { table, alias } => render_scan(table, alias.as_ref()),
            RelationalExpression::Join { kind, left, right, on } => {
                self.render_join(*kind, left, right, on)
            }
            RelationalExpression::Rename { input, alias } => {
                self.render_subquery(input, alias.as_str())
            }
            RelationalExpression::Filter { .. }
            | RelationalExpression::Project { .. }
            | RelationalExpression::Aggregate { .. }
            | RelationalExpression::Distinct { .. } => self.render_auto_subquery(source),
        }
    }

    fn render_join_operand(&mut self, operand: &RelationalExpression) -> String {
        match operand {
            RelationalExpression::Scan { table, alias } => render_scan(table, alias.as_ref()),
            RelationalExpression::Join { kind, left, right, on } => {
                format!("({})", self.render_join(*kind, left, right, on))
            }
            RelationalExpression::Rename { input, alias } => {
                self.render_subquery(input, alias.as_str())
            }
            RelationalExpression::Filter { .. } => {
                let (base, _) = collect_filters(operand);
                match base {
                    RelationalExpression::Scan { table, alias } => {
                        let exposed_alias = alias.as_ref().unwrap_or_else(|| table.name());
                        self.render_subquery(operand, exposed_alias.as_str())
                    }
                    RelationalExpression::Rename { alias, .. } => {
                        self.render_subquery(operand, alias.as_str())
                    }
                    RelationalExpression::Filter { .. }
                    | RelationalExpression::Project { .. }
                    | RelationalExpression::Join { .. }
                    | RelationalExpression::Aggregate { .. }
                    | RelationalExpression::Distinct { .. } => self.render_auto_subquery(operand),
                }
            }
            RelationalExpression::Project { .. }
            | RelationalExpression::Aggregate { .. }
            | RelationalExpression::Distinct { .. } => self.render_auto_subquery(operand),
        }
    }

    fn render_auto_subquery(&mut self, plan: &RelationalExpression) -> String {
        let alias = self.next_subquery_alias();
        self.render_subquery(plan, &alias)
    }

    fn render_subquery(&mut self, plan: &RelationalExpression, alias: &str) -> String {
        let inner = self.render_query(plan, SelectDistinct::All);
        format!("({inner}) AS {}", quote_ident(alias))
    }

    fn render_join(
        &mut self,
        kind: JoinKind,
        left: &RelationalExpression,
        right: &RelationalExpression,
        on: &ScalarExpression,
    ) -> String {
        let left_sql = self.render_join_operand(left);
        let right_sql = self.render_join_operand(right);
        let kind_sql = match kind {
            JoinKind::Inner => "INNER JOIN",
            JoinKind::Left => "LEFT JOIN",
        };
        let on_sql = render_scalar(on, ColumnScope::Qualified);
        format!("{left_sql} {kind_sql} {right_sql} ON ({on_sql})")
    }
}

fn render_aggregate_select_list(
    group_by: &[ColumnRef],
    aggregates: &[AggregateExpression],
    scope: ColumnScope,
) -> String {
    let mut items = Vec::with_capacity(group_by.len() + aggregates.len());
    for col_ref in group_by {
        let expr_sql = render_column_ref(col_ref, scope);
        let bare_name = quote_ident(col_ref.column.as_str());
        items.push(format!("{expr_sql} AS {bare_name}"));
    }
    for agg in aggregates {
        items.push(render_aggregate_expr(agg, scope));
    }
    if items.is_empty() {
        return String::from("*");
    }
    items.join(", ")
}

fn render_aggregate_expr(agg: &AggregateExpression, scope: ColumnScope) -> String {
    let alias = quote_ident(agg.alias.as_str());
    let op_sql = match &agg.op {
        AggOp::CountStar => String::from("COUNT(*)"),
        AggOp::CountColumn(col_ref) => format!("COUNT({})", render_column_ref(col_ref, scope)),
        AggOp::Sum(col_ref) => {
            // DuckDB SUM(HUGEINT) yields DECIMAL(38,0), which can promote to DOUBLE with HUGEINT.
            format!("CAST(SUM({}) AS HUGEINT)", render_column_ref(col_ref, scope))
        }
    };
    format!("{op_sql} AS {alias}")
}

fn render_group_by_clause(group_by: &[ColumnRef], scope: ColumnScope) -> String {
    if group_by.is_empty() {
        // SQL ungrouped global aggregates omit GROUP BY and return 1 row on empty input.
        return String::new();
    }
    let columns = group_by
        .iter()
        .map(|col_ref| render_column_ref(col_ref, scope))
        .collect::<Vec<_>>()
        .join(", ");
    format!(" GROUP BY {columns}")
}

fn collect_filters(
    mut plan: &RelationalExpression,
) -> (&RelationalExpression, Vec<&ScalarExpression>) {
    let mut predicates = Vec::new();
    loop {
        match plan {
            RelationalExpression::Filter { input, predicate } => {
                predicates.push(predicate);
                plan = input;
            }
            RelationalExpression::Scan { .. }
            | RelationalExpression::Project { .. }
            | RelationalExpression::Join { .. }
            | RelationalExpression::Aggregate { .. }
            | RelationalExpression::Distinct { .. }
            | RelationalExpression::Rename { .. } => {
                predicates.reverse();
                return (plan, predicates);
            }
        }
    }
}

fn column_scope_for_source(source: &RelationalExpression) -> ColumnScope {
    match source {
        RelationalExpression::Scan { .. }
        | RelationalExpression::Join { .. }
        | RelationalExpression::Rename { .. } => ColumnScope::Qualified,
        RelationalExpression::Filter { .. }
        | RelationalExpression::Project { .. }
        | RelationalExpression::Aggregate { .. }
        | RelationalExpression::Distinct { .. } => ColumnScope::Unqualified,
    }
}

fn render_scan(table: &TableName, alias: Option<&RelationName>) -> String {
    let quoted_table = quote_table(table);
    match alias {
        Some(table_alias) => format!("{quoted_table} AS {}", quote_ident(table_alias.as_str())),
        None => quoted_table,
    }
}

fn render_projection_items(items: &[ProjectionItem], scope: ColumnScope) -> String {
    if items.is_empty() {
        return String::from("*");
    }
    items
        .iter()
        .map(|item| {
            format!("{} AS {}", render_scalar(&item.expr, scope), quote_ident(item.alias.as_str()))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_where_clause(predicates: &[&ScalarExpression], scope: ColumnScope) -> String {
    let mut rendered = predicates.iter().map(|pred| render_scalar(pred, scope));
    let Some(first) = rendered.next() else {
        return String::new();
    };
    let combined = rendered.fold(first, |acc, next| format!("(({acc}) AND ({next}))"));
    format!(" WHERE {combined}")
}

fn render_scalar(expr: &ScalarExpression, scope: ColumnScope) -> String {
    match expr {
        ScalarExpression::Column(col_ref) => render_column_ref(col_ref, scope),
        ScalarExpression::Literal(literal) => render_literal(literal),
        ScalarExpression::Unary { op, expr: inner } => render_unary(*op, inner, scope),
        ScalarExpression::Binary { op, left, right } => render_binary(*op, left, right, scope),
    }
}

fn render_column_ref(col_ref: &ColumnRef, scope: ColumnScope) -> String {
    let column = quote_ident(col_ref.column.as_str());
    match scope {
        ColumnScope::Qualified => match &col_ref.table {
            Some(table) => match table.schema() {
                Some(schema) => format!(
                    "{}.{}.{column}",
                    quote_ident(schema.as_str()),
                    quote_ident(table.name().as_str())
                ),
                None => format!("{}.{column}", quote_ident(table.name().as_str())),
            },
            None => column,
        },
        ColumnScope::Unqualified => column,
    }
}

fn render_literal(literal: &Literal) -> String {
    match literal {
        Literal::Null => String::from("NULL"),
        Literal::TypedNull(ty) => format!("CAST(NULL AS {})", sql_type_name(*ty)),
        Literal::Int(value) => value.to_string(),
        Literal::Bool(true) => String::from("TRUE"),
        Literal::Bool(false) => String::from("FALSE"),
        Literal::Text(text) => quote_text(text),
        Literal::Date(date) => format!("DATE '{}'", duckdb_date_text(*date)),
        Literal::Timestamp(timestamp) => {
            format!("TIMESTAMP '{}'", duckdb_timestamp_text(*timestamp, ""))
        }
        Literal::TimestampTz(timestamp) => {
            format!("TIMESTAMPTZ '{}'", duckdb_timestamp_text(*timestamp, "+00"))
        }
    }
}

fn duckdb_date_text(date: Date) -> String {
    date.civil().map_or_else(|| date.to_string(), duckdb_civil_date_text)
}

fn duckdb_timestamp_text(timestamp: Timestamp, utc_offset: &str) -> String {
    let Some((date, time)) = timestamp.civil() else {
        return timestamp.to_string();
    };
    format!(
        "{} {:02}:{:02}:{:02}.{:06}{utc_offset}",
        duckdb_civil_date_text(date),
        time.hour,
        time.minute,
        time.second,
        time.microsecond
    )
}

// DuckDB writes and parses astronomical year 0 as `0001-..-.. (BC)` with the era right after the
// date part, where PostgreSQL appends ` BC` after the time and offset.
fn duckdb_civil_date_text(date: CivilDate) -> String {
    let (year, era) = if date.year > 0 {
        (i64::from(date.year), "")
    } else {
        (1 - i64::from(date.year), " (BC)")
    };
    format!("{year:04}-{:02}-{:02}{era}", date.month, date.day)
}

fn render_unary(op: UnaryOp, expr: &ScalarExpression, scope: ColumnScope) -> String {
    let inner = render_scalar(expr, scope);
    match op {
        UnaryOp::Not => format!("(NOT ({inner}))"),
        UnaryOp::Neg => format!("(- ({inner}))"),
        UnaryOp::IsNull => format!("(({inner}) IS NULL)"),
        UnaryOp::IsNotNull => format!("(({inner}) IS NOT NULL)"),
    }
}

fn render_binary(
    op: BinaryOp,
    left: &ScalarExpression,
    right: &ScalarExpression,
    scope: ColumnScope,
) -> String {
    let left_sql = render_scalar(left, scope);
    let right_sql = render_scalar(right, scope);
    let op_sql = match op {
        BinaryOp::Eq => "=",
        BinaryOp::Neq => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Lte => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Gte => ">=",
        BinaryOp::And => "AND",
        BinaryOp::Or => "OR",
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
    };
    format!("(({left_sql}) {op_sql} ({right_sql}))")
}

fn quote_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}
