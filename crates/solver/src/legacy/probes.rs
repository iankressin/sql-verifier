use std::iter;

use sqlws_ir::{
    AggOp, AggregateExpression, BinaryOp, ColumnName, ColumnRef, JoinKind, Literal, Message, Piece,
    Probe, ProjectionItem, RelationalExpression, ScalarExpression, TableName, UnaryOp,
};

const COUNT_ALIAS: &str = "dup_count";
const COUNT_ALIAS_SUFFIX: char = '_';
const INPUT_TOTAL: &str = "input_total";
const OUTPUT_TOTAL: &str = "output_total";
const CHILD_KEY: &str = "child_key";
const PARENT_KEY: &str = "parent_key";
const PARENT_HIT: &str = "hit";

pub(super) fn null_rows(subject: RelationalExpression, column: &ColumnName) -> Probe {
    let rows = filter(subject, unary(UnaryOp::IsNull, column_expr(column)));
    Probe { rows, says: Message(vec![Piece::Text(format!("{column} is NULL"))]) }
}

pub(super) fn duplicate_keys(
    subject: RelationalExpression,
    columns: &[ColumnName],
    nulls_distinct: bool,
) -> Probe {
    let count = count_alias(columns);
    let groups = RelationalExpression::Aggregate {
        input: Box::new(rows_that_can_collide(subject, columns, nulls_distinct)),
        group_by: columns.iter().cloned().map(ColumnRef::unqualified).collect(),
        aggregates: vec![AggregateExpression { op: AggOp::CountStar, alias: count.clone() }],
    };
    let more_than_one = binary(BinaryOp::Gt, column_expr(&count), int_literal(1));
    Probe { rows: filter(groups, more_than_one), says: duplicate_keys_message(columns, count) }
}

pub(super) fn totals_differ(
    input_table: &TableName,
    input_column: &ColumnName,
    subject: RelationalExpression,
    output_column: &ColumnName,
) -> Probe {
    let input_total = ColumnName::new(INPUT_TOTAL);
    let output_total = ColumnName::new(OUTPUT_TOTAL);
    let both_totals = RelationalExpression::Join {
        kind: JoinKind::Inner,
        left: Box::new(total(scan(input_table), input_column, &input_total)),
        right: Box::new(total(subject, output_column, &output_total)),
        on: bool_literal(true),
    };
    let rows = filter(both_totals, totals_disagree(&input_total, &output_total));
    let says = Message(vec![
        Piece::Text(format!("output {output_column} sums to ")),
        Piece::Count(output_total),
        Piece::Text(format!(", {input_table}.{input_column} sums to ")),
        Piece::Count(input_total),
    ]);
    Probe { rows, says }
}

pub(super) fn missing_parents(
    child_table: &TableName,
    child_column: &ColumnName,
    parent_table: &TableName,
    parent_column: &ColumnName,
) -> Probe {
    let child_key = ColumnName::new(CHILD_KEY);
    let parent_key = ColumnName::new(PARENT_KEY);
    let hit = ColumnName::new(PARENT_HIT);
    let child = project(scan(child_table), vec![item(column_expr(child_column), &child_key)]);
    let parent = project(
        scan(parent_table),
        vec![item(column_expr(parent_column), &parent_key), item(bool_literal(true), &hit)],
    );
    let joined = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(child),
        right: Box::new(parent),
        on: binary(BinaryOp::Eq, column_expr(&child_key), column_expr(&parent_key)),
    };
    let rows = filter(joined, unmatched_non_null_key(&child_key, &hit));
    let says = Message(vec![
        Piece::Text(format!("{child_column} = ")),
        Piece::Value(child_key),
        Piece::Text(format!(" has no match in {parent_table}.{parent_column}")),
    ]);
    Probe { rows, says }
}

pub(super) fn scan(table: &TableName) -> RelationalExpression {
    RelationalExpression::Scan { table: table.clone(), alias: None }
}

fn count_alias(columns: &[ColumnName]) -> ColumnName {
    let mut alias = String::from(COUNT_ALIAS);
    while columns.iter().any(|column| column.as_str() == alias) {
        alias.push(COUNT_ALIAS_SUFFIX);
    }
    ColumnName::new(alias)
}

// SQL UNIQUE NULLS DISTINCT never lets a key holding a NULL collide, so such rows cannot be
// duplicates; NULLS NOT DISTINCT groups NULL with NULL, as GROUP BY does.
fn rows_that_can_collide(
    subject: RelationalExpression,
    columns: &[ColumnName],
    nulls_distinct: bool,
) -> RelationalExpression {
    if !nulls_distinct {
        return subject;
    }
    let Some((first, rest)) = columns.split_first() else {
        return subject;
    };
    let key_is_not_null = |column: &ColumnName| unary(UnaryOp::IsNotNull, column_expr(column));
    filter(subject, all_of(key_is_not_null(first), rest.iter().map(key_is_not_null)))
}

fn duplicate_keys_message(columns: &[ColumnName], count: ColumnName) -> Message {
    let mut pieces = vec![Piece::Text(String::from("key"))];
    let separators = iter::once(" ").chain(iter::repeat(", "));
    for (separator, column) in separators.zip(columns) {
        push_text(&mut pieces, &format!("{separator}{column} = "));
        pieces.push(Piece::Value(column.clone()));
    }
    push_text(&mut pieces, " appears in ");
    pieces.push(Piece::Count(count));
    pieces.push(Piece::Text(String::from(" rows")));
    Message(pieces)
}

fn push_text(pieces: &mut Vec<Piece>, text: &str) {
    if let Some(Piece::Text(last)) = pieces.last_mut() {
        last.push_str(text);
        return;
    }
    pieces.push(Piece::Text(text.to_owned()));
}

fn total(
    source: RelationalExpression,
    column: &ColumnName,
    alias: &ColumnName,
) -> RelationalExpression {
    let sum = RelationalExpression::Aggregate {
        input: Box::new(source),
        group_by: Vec::new(),
        aggregates: vec![AggregateExpression {
            op: AggOp::Sum(ColumnRef::unqualified(column.clone())),
            alias: alias.clone(),
        }],
    };
    project(sum, vec![item(column_expr(alias), alias)])
}

// SQL SUM over zero non-NULL rows returns NULL; the law reads a NULL total as 0, so a NULL total
// differs only from a non-NULL total that is not 0. Comparing int with numeric promotes the int.
fn totals_disagree(input_total: &ColumnName, output_total: &ColumnName) -> ScalarExpression {
    let only_output = all_of(
        unary(UnaryOp::IsNull, column_expr(input_total)),
        [
            unary(UnaryOp::IsNotNull, column_expr(output_total)),
            binary(BinaryOp::Neq, column_expr(output_total), int_literal(0)),
        ],
    );
    let only_input = all_of(
        unary(UnaryOp::IsNotNull, column_expr(input_total)),
        [
            unary(UnaryOp::IsNull, column_expr(output_total)),
            binary(BinaryOp::Neq, column_expr(input_total), int_literal(0)),
        ],
    );
    let both = all_of(
        unary(UnaryOp::IsNotNull, column_expr(input_total)),
        [
            unary(UnaryOp::IsNotNull, column_expr(output_total)),
            binary(BinaryOp::Neq, column_expr(input_total), column_expr(output_total)),
        ],
    );
    any_of(only_output, [only_input, both])
}

// SQL `=` is never TRUE for a NULL key, and LEFT JOIN NULL-pads `hit` exactly on a child row
// that no present parent row matches.
fn unmatched_non_null_key(child_key: &ColumnName, hit: &ColumnName) -> ScalarExpression {
    binary(
        BinaryOp::And,
        unary(UnaryOp::IsNull, column_expr(hit)),
        unary(UnaryOp::IsNotNull, column_expr(child_key)),
    )
}

fn all_of(
    first: ScalarExpression,
    rest: impl IntoIterator<Item = ScalarExpression>,
) -> ScalarExpression {
    rest.into_iter().fold(first, |left, right| binary(BinaryOp::And, left, right))
}

fn any_of(
    first: ScalarExpression,
    rest: impl IntoIterator<Item = ScalarExpression>,
) -> ScalarExpression {
    rest.into_iter().fold(first, |left, right| binary(BinaryOp::Or, left, right))
}

fn filter(input: RelationalExpression, predicate: ScalarExpression) -> RelationalExpression {
    RelationalExpression::Filter { input: Box::new(input), predicate }
}

fn project(input: RelationalExpression, items: Vec<ProjectionItem>) -> RelationalExpression {
    RelationalExpression::Project { input: Box::new(input), items }
}

fn item(expr: ScalarExpression, alias: &ColumnName) -> ProjectionItem {
    ProjectionItem { expr, alias: alias.clone() }
}

fn column_expr(column: &ColumnName) -> ScalarExpression {
    ScalarExpression::Column(ColumnRef::unqualified(column.clone()))
}

fn unary(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Unary { op, expr: Box::new(expr) }
}

fn binary(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
}

const fn int_literal(value: i64) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Int(value))
}

const fn bool_literal(value: bool) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Bool(value))
}
