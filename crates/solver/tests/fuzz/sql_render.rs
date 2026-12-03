use sqlws_ir::{
    AggOp, AggregateExpression, BinaryOp, ColumnRef, JoinKind, Literal, ProjectionItem,
    RelationalExpression, ScalarExpression, TableName, UnaryOp,
};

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

#[must_use]
pub fn render_sql(plan: &RelationalExpression) -> String {
    render_query(plan, SelectDistinct::All)
}

fn render_query(plan: &RelationalExpression, distinct: SelectDistinct) -> String {
    match plan {
        RelationalExpression::Distinct { input } => render_query(input, SelectDistinct::Distinct),
        RelationalExpression::Project { input, items } => render_project(input, items, distinct),
        RelationalExpression::Aggregate { input, group_by, aggregates } => {
            render_aggregate_select(input, group_by, aggregates, distinct)
        }
        RelationalExpression::Filter { .. } => render_filtered_star(plan, distinct),
        RelationalExpression::Scan { .. } | RelationalExpression::Join { .. } => {
            let from_sql = render_from_source(plan);
            format!("{} * FROM {from_sql}", distinct.keyword())
        }
    }
}

fn render_project(
    input: &RelationalExpression,
    items: &[ProjectionItem],
    distinct: SelectDistinct,
) -> String {
    match input {
        RelationalExpression::Aggregate { input: agg_input, group_by, aggregates } => {
            let inner =
                render_aggregate_select(agg_input, group_by, aggregates, SelectDistinct::All);
            let projection = render_projection_items(items, ColumnScope::Unqualified);
            format!(
                "{} {projection} FROM ({inner}) AS {}",
                distinct.keyword(),
                quote_ident("__agg")
            )
        }
        RelationalExpression::Scan { .. }
        | RelationalExpression::Filter { .. }
        | RelationalExpression::Project { .. }
        | RelationalExpression::Join { .. }
        | RelationalExpression::Distinct { .. } => {
            let (base, predicates) = collect_filters(input);
            let scope = column_scope_for_source(base);
            let projection = render_projection_items(items, scope);
            let from_sql = render_from_source(base);
            let where_sql = render_where_clause(&predicates, scope);
            format!("{} {projection} FROM {from_sql}{where_sql}", distinct.keyword())
        }
    }
}

fn render_filtered_star(plan: &RelationalExpression, distinct: SelectDistinct) -> String {
    let (base, predicates) = collect_filters(plan);
    let scope = column_scope_for_source(base);
    let from_sql = render_from_source(base);
    let where_sql = render_where_clause(&predicates, scope);
    format!("{} * FROM {from_sql}{where_sql}", distinct.keyword())
}

fn render_aggregate_select(
    input: &RelationalExpression,
    group_by: &[ColumnRef],
    aggregates: &[AggregateExpression],
    distinct: SelectDistinct,
) -> String {
    let (base, predicates) = collect_filters(input);
    let scope = column_scope_for_source(base);
    let select_list = render_aggregate_select_list(group_by, aggregates, scope);
    let from_sql = render_from_source(base);
    let where_sql = render_where_clause(&predicates, scope);
    let group_by_sql = render_group_by_clause(group_by, scope);
    format!("{} {select_list} FROM {from_sql}{where_sql}{group_by_sql}", distinct.keyword())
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
            | RelationalExpression::Distinct { .. } => {
                predicates.reverse();
                return (plan, predicates);
            }
        }
    }
}

fn column_scope_for_source(source: &RelationalExpression) -> ColumnScope {
    match source {
        RelationalExpression::Scan { .. } | RelationalExpression::Join { .. } => {
            ColumnScope::Qualified
        }
        RelationalExpression::Filter { .. }
        | RelationalExpression::Project { .. }
        | RelationalExpression::Aggregate { .. }
        | RelationalExpression::Distinct { .. } => ColumnScope::Unqualified,
    }
}

fn render_from_source(source: &RelationalExpression) -> String {
    match source {
        RelationalExpression::Scan { table, alias } => render_scan(table, alias.as_ref()),
        RelationalExpression::Join { kind, left, right, on } => render_join(*kind, left, right, on),
        RelationalExpression::Filter { .. }
        | RelationalExpression::Project { .. }
        | RelationalExpression::Aggregate { .. }
        | RelationalExpression::Distinct { .. } => render_subquery(source, "__sub"),
    }
}

fn render_join_operand(operand: &RelationalExpression) -> String {
    match operand {
        RelationalExpression::Scan { table, alias } => render_scan(table, alias.as_ref()),
        RelationalExpression::Join { kind, left, right, on } => {
            format!("({})", render_join(*kind, left, right, on))
        }
        RelationalExpression::Filter { .. } => {
            let (base, _) = collect_filters(operand);
            match base {
                RelationalExpression::Scan { table, alias } => {
                    let exposed_alias = alias.as_ref().unwrap_or(table);
                    render_subquery(operand, exposed_alias.as_str())
                }
                RelationalExpression::Filter { .. }
                | RelationalExpression::Project { .. }
                | RelationalExpression::Join { .. }
                | RelationalExpression::Aggregate { .. }
                | RelationalExpression::Distinct { .. } => render_subquery(operand, "__sub"),
            }
        }
        RelationalExpression::Project { .. }
        | RelationalExpression::Aggregate { .. }
        | RelationalExpression::Distinct { .. } => render_subquery(operand, "__sub"),
    }
}

fn render_subquery(plan: &RelationalExpression, alias: &str) -> String {
    format!("({}) AS {}", render_sql(plan), quote_ident(alias))
}

fn render_scan(table: &TableName, alias: Option<&TableName>) -> String {
    let quoted_table = quote_ident(table.as_str());
    match alias {
        Some(table_alias) => format!("{quoted_table} AS {}", quote_ident(table_alias.as_str())),
        None => quoted_table,
    }
}

fn render_join(
    kind: JoinKind,
    left: &RelationalExpression,
    right: &RelationalExpression,
    on: &ScalarExpression,
) -> String {
    let left_sql = render_join_operand(left);
    let right_sql = render_join_operand(right);
    let kind_sql = match kind {
        JoinKind::Inner => "INNER JOIN",
        JoinKind::Left => "LEFT JOIN",
    };
    let on_sql = render_scalar(on, ColumnScope::Qualified);
    format!("{left_sql} {kind_sql} {right_sql} ON ({on_sql})")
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
            Some(table) => format!("{}.{column}", quote_ident(table.as_str())),
            None => column,
        },
        ColumnScope::Unqualified => column,
    }
}

fn render_literal(literal: &Literal) -> String {
    match literal {
        Literal::Null => String::from("NULL"),
        Literal::Int(value) => value.to_string(),
        Literal::Bool(true) => String::from("TRUE"),
        Literal::Bool(false) => String::from("FALSE"),
        Literal::Text(text) => quote_text(text),
    }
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

fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn quote_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{
        AggOp, AggregateExpression, BinaryOp, ColumnName, ColumnRef, JoinKind, Literal,
        ProjectionItem, RelationalExpression, ScalarExpression, TableName, UnaryOp,
    };

    use super::render_sql;

    fn scan(table: &str, alias: Option<&str>) -> RelationalExpression {
        RelationalExpression::Scan {
            table: TableName::new(table),
            alias: alias.map(TableName::new),
        }
    }

    fn qcol(table: &str, column: &str) -> ScalarExpression {
        ScalarExpression::Column(ColumnRef::qualified(
            TableName::new(table),
            ColumnName::new(column),
        ))
    }

    fn ucol(column: &str) -> ScalarExpression {
        ScalarExpression::Column(ColumnRef::unqualified(ColumnName::new(column)))
    }

    fn proj_item(expr: ScalarExpression, alias: &str) -> ProjectionItem {
        ProjectionItem { expr, alias: ColumnName::new(alias) }
    }

    fn unary(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
        ScalarExpression::Unary { op, expr: Box::new(expr) }
    }

    fn binary(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
        ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
    }

    #[test]
    fn renders_literals_escaping_and_operators() {
        let plan = RelationalExpression::Project {
            input: Box::new(scan("a\"b", Some("t\"1"))),
            items: vec![
                proj_item(ScalarExpression::Literal(Literal::Null), "n"),
                proj_item(ScalarExpression::Literal(Literal::Int(-7)), "i"),
                proj_item(ScalarExpression::Literal(Literal::Bool(true)), "bt"),
                proj_item(ScalarExpression::Literal(Literal::Bool(false)), "bf"),
                proj_item(ScalarExpression::Literal(Literal::Text(String::from("it's"))), "s"),
                proj_item(unary(UnaryOp::Not, qcol("t\"1", "f")), "un"),
                proj_item(unary(UnaryOp::Neg, qcol("t\"1", "x")), "ug"),
                proj_item(unary(UnaryOp::IsNull, qcol("t\"1", "x")), "in"),
                proj_item(unary(UnaryOp::IsNotNull, qcol("t\"1", "x")), "inn"),
                proj_item(binary(BinaryOp::Add, qcol("t\"1", "x"), qcol("t\"1", "y")), "sum_xy"),
            ],
        };
        assert_eq!(
            render_sql(&plan),
            concat!(
                r#"SELECT NULL AS "n", -7 AS "i", TRUE AS "bt", FALSE AS "bf", 'it''s' AS "s", "#,
                r#"(NOT ("t""1"."f")) AS "un", (- ("t""1"."x")) AS "ug", "#,
                r#"(("t""1"."x") IS NULL) AS "in", (("t""1"."x") IS NOT NULL) AS "inn", "#,
                r#"(("t""1"."x") + ("t""1"."y")) AS "sum_xy" FROM "a""b" AS "t""1""#,
            )
        );
    }

    #[test]
    fn renders_distinct_flat_project_stacked_filters_and_nested_joins() {
        let inner_join = RelationalExpression::Join {
            kind: JoinKind::Inner,
            left: Box::new(scan("a", None)),
            right: Box::new(scan("b", None)),
            on: binary(BinaryOp::Eq, qcol("a", "id"), qcol("b", "a_id")),
        };
        let outer_join = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(inner_join),
            right: Box::new(scan("c", Some("c1"))),
            on: binary(BinaryOp::Neq, qcol("b", "id"), qcol("c1", "b_id")),
        };
        let filter1 = RelationalExpression::Filter {
            input: Box::new(outer_join),
            predicate: binary(
                BinaryOp::Gt,
                qcol("a", "x"),
                ScalarExpression::Literal(Literal::Int(0)),
            ),
        };
        let filter2 = RelationalExpression::Filter {
            input: Box::new(filter1),
            predicate: binary(
                BinaryOp::Lte,
                qcol("a", "x"),
                ScalarExpression::Literal(Literal::Int(10)),
            ),
        };
        let plan = RelationalExpression::Distinct {
            input: Box::new(RelationalExpression::Project {
                input: Box::new(filter2),
                items: vec![proj_item(qcol("a", "id"), "id")],
            }),
        };
        assert_eq!(
            render_sql(&plan),
            concat!(
                r#"SELECT DISTINCT "a"."id" AS "id" FROM "#,
                r#"("a" INNER JOIN "b" ON ((("a"."id") = ("b"."a_id")))) "#,
                r#"LEFT JOIN "c" AS "c1" ON ((("b"."id") != ("c1"."b_id"))) "#,
                r#"WHERE (((("a"."x") > (0))) AND ((("a"."x") <= (10))))"#,
            )
        );
    }

    #[test]
    fn renders_project_over_grouped_aggregate() {
        let grouped_agg = RelationalExpression::Aggregate {
            input: Box::new(RelationalExpression::Filter {
                input: Box::new(scan("orders", None)),
                predicate: binary(
                    BinaryOp::Gte,
                    qcol("orders", "amt"),
                    ScalarExpression::Literal(Literal::Int(0)),
                ),
            }),
            group_by: vec![ColumnRef::qualified(TableName::new("orders"), ColumnName::new("cust"))],
            aggregates: vec![
                AggregateExpression { op: AggOp::CountStar, alias: ColumnName::new("cnt") },
                AggregateExpression {
                    op: AggOp::CountColumn(ColumnRef::qualified(
                        TableName::new("orders"),
                        ColumnName::new("amt"),
                    )),
                    alias: ColumnName::new("nn"),
                },
                AggregateExpression {
                    op: AggOp::Sum(ColumnRef::qualified(
                        TableName::new("orders"),
                        ColumnName::new("amt"),
                    )),
                    alias: ColumnName::new("total"),
                },
            ],
        };
        let grouped_plan = RelationalExpression::Project {
            input: Box::new(grouped_agg),
            items: vec![
                proj_item(qcol("orders", "cust"), "customer"),
                proj_item(
                    binary(
                        BinaryOp::Sub,
                        ucol("total"),
                        ScalarExpression::Literal(Literal::Int(1)),
                    ),
                    "adj",
                ),
            ],
        };
        assert_eq!(
            render_sql(&grouped_plan),
            concat!(
                r#"SELECT "cust" AS "customer", (("total") - (1)) AS "adj" FROM ("#,
                r#"SELECT "orders"."cust" AS "cust", COUNT(*) AS "cnt", "#,
                r#"COUNT("orders"."amt") AS "nn", CAST(SUM("orders"."amt") AS HUGEINT) AS "total" "#,
                r#"FROM "orders" WHERE (("orders"."amt") >= (0)) GROUP BY "orders"."cust""#,
                r#") AS "__agg""#,
            )
        );
    }

    #[test]
    fn renders_project_over_global_aggregate() {
        let global_plan = RelationalExpression::Project {
            input: Box::new(RelationalExpression::Aggregate {
                input: Box::new(scan("orders", None)),
                group_by: Vec::new(),
                aggregates: vec![AggregateExpression {
                    op: AggOp::Sum(ColumnRef::qualified(
                        TableName::new("orders"),
                        ColumnName::new("amt"),
                    )),
                    alias: ColumnName::new("total"),
                }],
            }),
            items: vec![proj_item(ucol("total"), "total")],
        };
        assert_eq!(
            render_sql(&global_plan),
            concat!(
                r#"SELECT "total" AS "total" FROM ("#,
                r#"SELECT CAST(SUM("orders"."amt") AS HUGEINT) AS "total" FROM "orders""#,
                r#") AS "__agg""#,
            )
        );
    }

    #[test]
    fn renders_non_canonical_nesting_via_subquery_alias() {
        let inner_proj = RelationalExpression::Project {
            input: Box::new(scan("t", None)),
            items: vec![proj_item(qcol("t", "x"), "x")],
        };
        let outer_proj = RelationalExpression::Project {
            input: Box::new(RelationalExpression::Filter {
                input: Box::new(inner_proj),
                predicate: binary(
                    BinaryOp::Or,
                    binary(BinaryOp::Lt, ucol("x"), ScalarExpression::Literal(Literal::Int(0))),
                    binary(
                        BinaryOp::And,
                        ucol("x"),
                        ScalarExpression::Literal(Literal::Bool(true)),
                    ),
                ),
            }),
            items: vec![proj_item(ucol("x"), "y")],
        };
        assert_eq!(
            render_sql(&outer_proj),
            concat!(
                r#"SELECT "x" AS "y" FROM (SELECT "t"."x" AS "x" FROM "t") AS "__sub" "#,
                r#"WHERE (((("x") < (0))) OR ((("x") AND (TRUE))))"#,
            )
        );
    }
}
