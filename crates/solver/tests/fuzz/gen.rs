use std::collections::BTreeSet;

use proptest::collection::vec;
use proptest::option::of;
use proptest::prelude::{BoxedStrategy, Just, Strategy, any};
use proptest::prop_oneof;
use proptest::sample::select;
use sqlws_ir::{
    AggOp, AggregateExpression, Axiom, BinaryOp, Catalog, ColumnDef, ColumnName, ColumnRef,
    JoinKind, Law, Literal, OutputColumn, OutputSchema, ProjectionItem, RelationalExpression,
    ScalarExpression, SqlType, TableName, TableSchema, UnaryOp, VerificationBound,
    VerificationSpec, validate_plan, validate_spec,
};

#[derive(Clone, Debug)]
pub struct FuzzCase {
    pub plan: RelationalExpression,
    pub spec: VerificationSpec,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum JoinShape {
    Plain,
    Aggregated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RefStyle {
    Qualified,
    PreferUnqualified,
}

#[derive(Clone, Debug)]
struct JoinSetup {
    catalog: Catalog,
    right_table: TableName,
}

#[derive(Clone, Debug)]
struct PlanWithSchema {
    plan: RelationalExpression,
    schema: OutputSchema,
}

const fn bound(value: usize) -> VerificationBound {
    match VerificationBound::new(value) {
        Some(bound) => bound,
        None => VerificationBound::MIN,
    }
}

#[must_use = "proptest strategies do nothing unless executed"]
pub fn single_table_case_strategy() -> BoxedStrategy<FuzzCase> {
    (single_table_catalog_strategy(), (2_usize..=3_usize).prop_map(bound))
        .prop_flat_map(|(catalog, max_bound)| {
            let plan_strategy = single_table_plan_strategy(&catalog);
            let axioms_strategy = axioms_strategy(&catalog);
            (Just(catalog), Just(max_bound), plan_strategy, axioms_strategy)
        })
        .prop_flat_map(|(catalog, max_bound, built, axioms)| {
            let laws = laws_strategy(&catalog, &built.schema);
            (Just(catalog), Just(max_bound), Just(built.plan), Just(axioms), laws)
        })
        .prop_map(|(catalog, max_bound, plan, axioms, laws)| {
            finalize_case(plan, VerificationSpec { catalog, axioms, laws, max_bound })
        })
        .boxed()
}

#[must_use = "proptest strategies do nothing unless executed"]
pub fn join_case_strategy() -> BoxedStrategy<FuzzCase> {
    build_join_case_strategy(JoinShape::Plain)
}

#[must_use = "proptest strategies do nothing unless executed"]
pub fn join_aggregate_case_strategy() -> BoxedStrategy<FuzzCase> {
    build_join_case_strategy(JoinShape::Aggregated)
}

fn build_join_case_strategy(shape: JoinShape) -> BoxedStrategy<FuzzCase> {
    join_setup_strategy()
        .prop_flat_map(move |setup| {
            let plan_strategy = join_plan_strategy(&setup, shape);
            let axioms_strategy = axioms_strategy(&setup.catalog);
            (Just(setup.catalog), plan_strategy, axioms_strategy)
        })
        .prop_flat_map(|(catalog, built, axioms)| {
            let laws = laws_strategy(&catalog, &built.schema);
            (Just(catalog), Just(built.plan), Just(axioms), laws)
        })
        .prop_map(|(catalog, plan, axioms, laws)| {
            finalize_case(plan, VerificationSpec { catalog, axioms, laws, max_bound: bound(2) })
        })
        .boxed()
}

fn finalize_case(plan: RelationalExpression, spec: VerificationSpec) -> FuzzCase {
    let output = validate_plan(&spec.catalog, &plan);
    assert!(output.is_ok(), "generated plan failed validate_plan: {output:?}");
    if let Ok(schema) = output {
        let spec_result = validate_spec(&spec, &schema);
        assert!(spec_result.is_ok(), "generated spec failed validate_spec: {spec_result:?}");
    }
    FuzzCase { plan, spec }
}

fn sql_type_strategy() -> BoxedStrategy<SqlType> {
    prop_oneof![Just(SqlType::Int), Just(SqlType::Bool), Just(SqlType::Text)].boxed()
}

fn column_def_strategy(
    name: &'static str,
    fixed_type: Option<SqlType>,
) -> BoxedStrategy<ColumnDef> {
    match fixed_type {
        Some(ty) => any::<bool>()
            .prop_map(move |nullable| ColumnDef { name: ColumnName::new(name), ty, nullable })
            .boxed(),
        None => (sql_type_strategy(), any::<bool>())
            .prop_map(move |(ty, nullable)| ColumnDef { name: ColumnName::new(name), ty, nullable })
            .boxed(),
    }
}

fn table_schema_strategy(
    table_name: &'static str,
    second_col: &'static str,
    third_col: &'static str,
) -> BoxedStrategy<(TableName, TableSchema)> {
    (
        column_def_strategy("c0", Some(SqlType::Int)),
        column_def_strategy(second_col, None),
        of(column_def_strategy(third_col, None)),
    )
        .prop_map(move |(col0, col1, col2)| {
            let mut columns = vec![col0, col1];
            if let Some(extra) = col2 {
                columns.push(extra);
            }
            (TableName::new(table_name), TableSchema { columns })
        })
        .boxed()
}

fn catalog_from_tables(tables: Vec<(TableName, TableSchema)>) -> Catalog {
    Catalog { tables: tables.into_iter().collect() }
}

fn single_table_catalog_strategy() -> BoxedStrategy<Catalog> {
    table_schema_strategy("t0", "c1", "c2").prop_map(|t0| catalog_from_tables(vec![t0])).boxed()
}

fn join_setup_strategy() -> BoxedStrategy<JoinSetup> {
    let two_table =
        (table_schema_strategy("t0", "c1", "c2"), table_schema_strategy("t1", "d1", "d2"))
            .prop_map(|(t0, t1)| JoinSetup {
                catalog: catalog_from_tables(vec![t0, t1]),
                right_table: TableName::new("t1"),
            });
    let self_join = single_table_catalog_strategy()
        .prop_map(|catalog| JoinSetup { catalog, right_table: TableName::new("t0") });
    prop_oneof![3 => two_table, 1 => self_join].boxed()
}

fn axioms_strategy(catalog: &Catalog) -> BoxedStrategy<Vec<Axiom>> {
    let not_nulls = not_null_axiom_candidates(catalog);
    let unique_singles = unique_single_axiom_candidates(catalog);
    let unique_pairs = unique_pair_axiom_candidates(catalog);
    let fks = foreign_key_axiom_candidates(catalog);
    let one_axiom = if fks.is_empty() {
        prop_oneof![
            2 => select(not_nulls),
            2 => select(unique_singles),
            2 => select(unique_pairs),
        ]
        .boxed()
    } else {
        prop_oneof![
            2 => select(not_nulls),
            2 => select(unique_singles),
            2 => select(unique_pairs),
            2 => select(fks),
        ]
        .boxed()
    };
    vec(one_axiom, 0..=3).prop_map(dedup_ordered).boxed()
}

fn not_null_axiom_candidates(catalog: &Catalog) -> Vec<Axiom> {
    let mut out = Vec::new();
    for (table_name, table) in &catalog.tables {
        for col in &table.columns {
            out.push(Axiom::NotNull { table: table_name.clone(), column: col.name.clone() });
        }
    }
    out
}

fn unique_single_axiom_candidates(catalog: &Catalog) -> Vec<Axiom> {
    let mut out = Vec::new();
    for (table_name, table) in &catalog.tables {
        for col in &table.columns {
            for nulls_distinct in [false, true] {
                out.push(Axiom::Unique {
                    table: table_name.clone(),
                    columns: vec![col.name.clone()],
                    nulls_distinct,
                });
            }
        }
    }
    out
}

fn unique_pair_axiom_candidates(catalog: &Catalog) -> Vec<Axiom> {
    let mut out = Vec::new();
    for (table_name, table) in &catalog.tables {
        push_unique_pair_axioms(table_name, table, &mut out);
    }
    out
}

fn push_unique_pair_axioms(table_name: &TableName, table: &TableSchema, out: &mut Vec<Axiom>) {
    for (i, first) in table.columns.iter().enumerate() {
        for second in table.columns.iter().skip(i + 1) {
            let columns = vec![first.name.clone(), second.name.clone()];
            out.push(Axiom::Unique {
                table: table_name.clone(),
                columns: columns.clone(),
                nulls_distinct: false,
            });
            out.push(Axiom::Unique { table: table_name.clone(), columns, nulls_distinct: true });
        }
    }
}

fn foreign_key_axiom_candidates(catalog: &Catalog) -> Vec<Axiom> {
    let t0_name = TableName::new("t0");
    let t1_name = TableName::new("t1");
    let (Some(parent), Some(child)) = (catalog.table(&t0_name), catalog.table(&t1_name)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child_col in &child.columns {
        for parent_col in &parent.columns {
            if child_col.ty == parent_col.ty {
                out.push(Axiom::ForeignKey {
                    child_table: t1_name.clone(),
                    child_column: child_col.name.clone(),
                    parent_table: t0_name.clone(),
                    parent_column: parent_col.name.clone(),
                });
            }
        }
    }
    out
}

fn dedup_ordered<T: Clone + Ord>(items: Vec<T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

fn scan_output_schema(
    catalog: &Catalog,
    table: &TableName,
    alias: Option<&TableName>,
) -> OutputSchema {
    let Some(table_schema) = catalog.table(table) else {
        return OutputSchema::default();
    };
    let qualifier = alias.cloned().unwrap_or_else(|| table.clone());
    let columns = table_schema
        .columns
        .iter()
        .map(|col| OutputColumn {
            qualifier: Some(qualifier.clone()),
            name: col.name.clone(),
            ty: col.ty,
            nullable: col.nullable,
        })
        .collect();
    OutputSchema { columns }
}

fn join_output_schema(kind: JoinKind, left: &OutputSchema, right: &OutputSchema) -> OutputSchema {
    let force_right_nullable = match kind {
        JoinKind::Inner => false,
        JoinKind::Left => true,
    };
    let mut columns = left.columns.clone();
    for col in &right.columns {
        let mut adjusted = col.clone();
        if force_right_nullable {
            adjusted.nullable = true;
        }
        columns.push(adjusted);
    }
    OutputSchema { columns }
}

fn single_table_plan_strategy(catalog: &Catalog) -> BoxedStrategy<PlanWithSchema> {
    let t0 = TableName::new("t0");
    let scan_catalog = catalog.clone();
    of(Just(TableName::new("a")))
        .prop_map(move |alias| {
            let schema = scan_output_schema(&scan_catalog, &t0, alias.as_ref());
            let plan = RelationalExpression::Scan { table: t0.clone(), alias };
            PlanWithSchema { plan, schema }
        })
        .prop_flat_map(optional_filter_strategy)
        .prop_flat_map(optional_aggregate_strategy)
        .prop_flat_map(project_strategy)
        .prop_flat_map(optional_distinct_strategy)
        .boxed()
}

fn join_plan_strategy(setup: &JoinSetup, shape: JoinShape) -> BoxedStrategy<PlanWithSchema> {
    let join_stage = join_stage_strategy(setup).prop_flat_map(optional_filter_strategy);
    match shape {
        JoinShape::Aggregated => {
            join_stage.prop_flat_map(aggregate_strategy).prop_flat_map(project_strategy).boxed()
        }
        JoinShape::Plain => join_stage
            .prop_flat_map(project_strategy)
            .prop_flat_map(optional_distinct_strategy)
            .boxed(),
    }
}

fn join_stage_strategy(setup: &JoinSetup) -> BoxedStrategy<PlanWithSchema> {
    let left_table = TableName::new("t0");
    let right_table = setup.right_table.clone();
    let left_alias = TableName::new("a");
    let right_alias = TableName::new("b");
    let left_schema = scan_output_schema(&setup.catalog, &left_table, Some(&left_alias));
    let right_schema = scan_output_schema(&setup.catalog, &right_table, Some(&right_alias));
    let kind_strategy = prop_oneof![Just(JoinKind::Inner), Just(JoinKind::Left)];
    kind_strategy
        .prop_flat_map(move |kind| {
            let combined = join_output_schema(kind, &left_schema, &right_schema);
            let on_strategy = join_on_strategy(&left_schema, &right_schema, &combined);
            let left_plan = RelationalExpression::Scan {
                table: left_table.clone(),
                alias: Some(left_alias.clone()),
            };
            let right_plan = RelationalExpression::Scan {
                table: right_table.clone(),
                alias: Some(right_alias.clone()),
            };
            on_strategy.prop_map(move |on| PlanWithSchema {
                plan: RelationalExpression::Join {
                    kind,
                    left: Box::new(left_plan.clone()),
                    right: Box::new(right_plan.clone()),
                    on,
                },
                schema: combined.clone(),
            })
        })
        .boxed()
}

fn optional_filter_strategy(input: PlanWithSchema) -> BoxedStrategy<PlanWithSchema> {
    let pred_strategy = predicate_strategy(&input.schema, 1);
    (any::<bool>(), pred_strategy)
        .prop_map(move |(apply_filter, predicate)| {
            if apply_filter {
                PlanWithSchema {
                    plan: RelationalExpression::Filter {
                        input: Box::new(input.plan.clone()),
                        predicate,
                    },
                    schema: input.schema.clone(),
                }
            } else {
                input.clone()
            }
        })
        .boxed()
}

fn optional_aggregate_strategy(input: PlanWithSchema) -> BoxedStrategy<PlanWithSchema> {
    any::<bool>()
        .prop_flat_map(move |apply_agg| {
            if apply_agg { aggregate_strategy(input.clone()) } else { Just(input.clone()).boxed() }
        })
        .boxed()
}

fn optional_distinct_strategy(input: PlanWithSchema) -> BoxedStrategy<PlanWithSchema> {
    any::<bool>()
        .prop_map(move |apply_distinct| {
            if apply_distinct {
                PlanWithSchema {
                    plan: RelationalExpression::Distinct { input: Box::new(input.plan.clone()) },
                    schema: input.schema.clone(),
                }
            } else {
                input.clone()
            }
        })
        .boxed()
}

fn aggregate_strategy(input: PlanWithSchema) -> BoxedStrategy<PlanWithSchema> {
    let single_groups = single_group_candidates(&input.schema);
    let pair_groups = pair_group_candidates(&input.schema);
    let group_mode = prop_oneof![
        2 => Just(Vec::new()),
        3 => select(single_groups),
        2 => select(pair_groups),
    ];
    let op_strategy = agg_op_strategy(&input.schema);
    group_mode
        .prop_flat_map(move |group_cols| {
            let agg_count = if group_cols.is_empty() {
                prop_oneof![3 => Just(1_usize), 2 => Just(2_usize)].boxed()
            } else {
                prop_oneof![1 => Just(0_usize), 3 => Just(1_usize), 2 => Just(2_usize)].boxed()
            };
            let ops = agg_count.prop_flat_map({
                let op_strategy = op_strategy.clone();
                move |count| vec(op_strategy.clone(), count)
            });
            (Just(group_cols), ops)
        })
        .prop_map(move |(group_cols, ops)| build_aggregate_node(&input, &group_cols, ops))
        .boxed()
}

fn build_aggregate_node(
    input: &PlanWithSchema,
    group_cols: &[OutputColumn],
    ops: Vec<AggOp>,
) -> PlanWithSchema {
    let group_by: Vec<ColumnRef> = group_cols
        .iter()
        .map(|col| column_ref_for(&input.schema, col, RefStyle::Qualified))
        .collect();
    let mut output_columns = group_cols.to_vec();
    let mut aggregates = Vec::with_capacity(ops.len());
    for (idx, op) in ops.into_iter().enumerate() {
        let alias = ColumnName::new(format!("agg{idx}"));
        let nullable = match op {
            AggOp::CountStar | AggOp::CountColumn(_) => false,
            AggOp::Sum(_) => true,
        };
        output_columns.push(OutputColumn {
            qualifier: None,
            name: alias.clone(),
            ty: SqlType::Int,
            nullable,
        });
        aggregates.push(AggregateExpression { op, alias });
    }
    PlanWithSchema {
        plan: RelationalExpression::Aggregate {
            input: Box::new(input.plan.clone()),
            group_by,
            aggregates,
        },
        schema: OutputSchema { columns: output_columns },
    }
}

fn single_group_candidates(schema: &OutputSchema) -> Vec<Vec<OutputColumn>> {
    schema.columns.iter().cloned().map(|col| vec![col]).collect()
}

fn pair_group_candidates(schema: &OutputSchema) -> Vec<Vec<OutputColumn>> {
    let mut pairs = Vec::new();
    for (i, first) in schema.columns.iter().enumerate() {
        for second in schema.columns.iter().skip(i + 1) {
            if first.name != second.name {
                pairs.push(vec![first.clone(), second.clone()]);
            }
        }
    }
    pairs
}

fn agg_op_strategy(schema: &OutputSchema) -> BoxedStrategy<AggOp> {
    let all_cols = col_ref_choices(schema, None);
    let int_cols = col_ref_choices(schema, Some(SqlType::Int));
    if int_cols.is_empty() {
        prop_oneof![
            1 => Just(AggOp::CountStar),
            1 => select(all_cols).prop_map(AggOp::CountColumn),
        ]
        .boxed()
    } else {
        prop_oneof![
            1 => Just(AggOp::CountStar),
            1 => select(all_cols).prop_map(AggOp::CountColumn),
            2 => select(int_cols).prop_map(AggOp::Sum),
        ]
        .boxed()
    }
}

fn project_strategy(input: PlanWithSchema) -> BoxedStrategy<PlanWithSchema> {
    let first_item = prop_oneof![
        4 => int_expr_strategy(&input.schema, 2).prop_map(|expr| (expr, SqlType::Int)),
        1 => any_proj_expr_strategy(&input.schema),
    ];
    let rest_items = vec(any_proj_expr_strategy(&input.schema), 0..=2);
    (first_item, rest_items)
        .prop_map(move |(first, rest)| {
            let mut items = Vec::with_capacity(1 + rest.len());
            let mut columns = Vec::with_capacity(1 + rest.len());
            for (idx, (expr, ty)) in std::iter::once(first).chain(rest).enumerate() {
                let alias = ColumnName::new(format!("p{idx}"));
                items.push(ProjectionItem { expr, alias: alias.clone() });
                columns.push(OutputColumn { qualifier: None, name: alias, ty, nullable: true });
            }
            PlanWithSchema {
                plan: RelationalExpression::Project { input: Box::new(input.plan.clone()), items },
                schema: OutputSchema { columns },
            }
        })
        .boxed()
}

fn any_proj_expr_strategy(schema: &OutputSchema) -> BoxedStrategy<(ScalarExpression, SqlType)> {
    let col_choices = typed_col_ref_choices(schema);
    prop_oneof![
        4 => select(col_choices).prop_map(|(col_ref, ty)| (ScalarExpression::Column(col_ref), ty)),
        3 => int_expr_strategy(schema, 2).prop_map(|expr| (expr, SqlType::Int)),
        2 => bool_expr_strategy(schema, 1).prop_map(|expr| (expr, SqlType::Bool)),
        1 => int_literal_strategy().prop_map(|expr| (expr, SqlType::Int)),
        1 => bool_literal_strategy().prop_map(|expr| (expr, SqlType::Bool)),
        1 => text_literal_strategy().prop_map(|expr| (expr, SqlType::Text)),
        1 => Just((ScalarExpression::Literal(Literal::Null), SqlType::Text)),
    ]
    .boxed()
}

fn column_ref_for(schema: &OutputSchema, col: &OutputColumn, style: RefStyle) -> ColumnRef {
    let unique_name = schema.columns.iter().filter(|other| other.name == col.name).count() == 1;
    if style == RefStyle::PreferUnqualified && unique_name {
        return ColumnRef::unqualified(col.name.clone());
    }
    match &col.qualifier {
        Some(table) => ColumnRef::qualified(table.clone(), col.name.clone()),
        None => ColumnRef::unqualified(col.name.clone()),
    }
}

fn col_ref_choices(schema: &OutputSchema, filter_ty: Option<SqlType>) -> Vec<ColumnRef> {
    let mut out = Vec::new();
    for col in &schema.columns {
        if let Some(expected) = filter_ty
            && col.ty != expected
        {
            continue;
        }
        let qualified = column_ref_for(schema, col, RefStyle::Qualified);
        let unqualified = column_ref_for(schema, col, RefStyle::PreferUnqualified);
        if unqualified != qualified {
            out.push(unqualified);
        }
        out.push(qualified);
    }
    out
}

fn typed_col_ref_choices(schema: &OutputSchema) -> Vec<(ColumnRef, SqlType)> {
    let mut out = Vec::new();
    for col in &schema.columns {
        let qualified = column_ref_for(schema, col, RefStyle::Qualified);
        let unqualified = column_ref_for(schema, col, RefStyle::PreferUnqualified);
        if unqualified != qualified {
            out.push((unqualified, col.ty));
        }
        out.push((qualified, col.ty));
    }
    out
}

fn int_literal_strategy() -> BoxedStrategy<ScalarExpression> {
    (-2_i64..=2_i64).prop_map(|value| ScalarExpression::Literal(Literal::Int(value))).boxed()
}

fn bool_literal_strategy() -> BoxedStrategy<ScalarExpression> {
    any::<bool>().prop_map(|value| ScalarExpression::Literal(Literal::Bool(value))).boxed()
}

fn text_literal_strategy() -> BoxedStrategy<ScalarExpression> {
    select(vec!["a", "b", "s0"])
        .prop_map(|value| ScalarExpression::Literal(Literal::Text(value.to_owned())))
        .boxed()
}

fn int_expr_strategy(schema: &OutputSchema, depth: u8) -> BoxedStrategy<ScalarExpression> {
    let leaf = int_leaf_strategy(schema);
    if depth == 0 {
        return leaf;
    }
    let child = int_expr_strategy(schema, depth - 1);
    let neg = child
        .clone()
        .prop_map(|expr| ScalarExpression::Unary { op: UnaryOp::Neg, expr: Box::new(expr) });
    let add = (child.clone(), child.clone()).prop_map(|(left, right)| ScalarExpression::Binary {
        op: BinaryOp::Add,
        left: Box::new(left),
        right: Box::new(right),
    });
    let sub = (child.clone(), child).prop_map(|(left, right)| ScalarExpression::Binary {
        op: BinaryOp::Sub,
        left: Box::new(left),
        right: Box::new(right),
    });
    prop_oneof![4 => leaf, 1 => neg, 1 => add, 1 => sub].boxed()
}

fn int_leaf_strategy(schema: &OutputSchema) -> BoxedStrategy<ScalarExpression> {
    let int_cols = col_ref_choices(schema, Some(SqlType::Int));
    if int_cols.is_empty() {
        int_literal_strategy()
    } else {
        prop_oneof![
            3 => select(int_cols).prop_map(ScalarExpression::Column),
            1 => int_literal_strategy(),
        ]
        .boxed()
    }
}

fn text_expr_strategy(schema: &OutputSchema) -> BoxedStrategy<ScalarExpression> {
    let text_cols = col_ref_choices(schema, Some(SqlType::Text));
    if text_cols.is_empty() {
        text_literal_strategy()
    } else {
        prop_oneof![
            3 => select(text_cols).prop_map(ScalarExpression::Column),
            1 => text_literal_strategy(),
        ]
        .boxed()
    }
}

fn bool_leaf_strategy(schema: &OutputSchema) -> BoxedStrategy<ScalarExpression> {
    let bool_cols = col_ref_choices(schema, Some(SqlType::Bool));
    if bool_cols.is_empty() {
        bool_literal_strategy()
    } else {
        prop_oneof![
            3 => select(bool_cols).prop_map(ScalarExpression::Column),
            1 => bool_literal_strategy(),
        ]
        .boxed()
    }
}

fn with_optional_null(inner: BoxedStrategy<ScalarExpression>) -> BoxedStrategy<ScalarExpression> {
    prop_oneof![
        5 => inner,
        1 => Just(ScalarExpression::Literal(Literal::Null)),
    ]
    .boxed()
}

fn predicate_strategy(schema: &OutputSchema, depth: u8) -> BoxedStrategy<ScalarExpression> {
    prop_oneof![
        7 => bool_expr_strategy(schema, depth),
        1 => Just(ScalarExpression::Literal(Literal::Null)),
    ]
    .boxed()
}

fn bool_expr_strategy(schema: &OutputSchema, depth: u8) -> BoxedStrategy<ScalarExpression> {
    let atom = bool_atom_strategy(schema);
    if depth == 0 {
        return atom;
    }
    let child = predicate_strategy(schema, depth - 1);
    let not_expr = child
        .clone()
        .prop_map(|expr| ScalarExpression::Unary { op: UnaryOp::Not, expr: Box::new(expr) });
    let and_expr = (child.clone(), child.clone()).prop_map(|(left, right)| {
        ScalarExpression::Binary { op: BinaryOp::And, left: Box::new(left), right: Box::new(right) }
    });
    let or_expr = (child.clone(), child).prop_map(|(left, right)| ScalarExpression::Binary {
        op: BinaryOp::Or,
        left: Box::new(left),
        right: Box::new(right),
    });
    prop_oneof![4 => atom, 2 => not_expr, 2 => and_expr, 2 => or_expr].boxed()
}

fn bool_atom_strategy(schema: &OutputSchema) -> BoxedStrategy<ScalarExpression> {
    let ord_cmp = ordering_comparison_strategy(schema);
    let eq_cmp = equality_comparison_strategy(schema);
    let null_check = null_check_strategy(schema);
    let bool_leaf = bool_leaf_strategy(schema);
    prop_oneof![
        3 => ord_cmp,
        3 => eq_cmp,
        2 => null_check,
        2 => bool_leaf,
    ]
    .boxed()
}

fn ordering_comparison_strategy(schema: &OutputSchema) -> BoxedStrategy<ScalarExpression> {
    let op = prop_oneof![
        Just(BinaryOp::Lt),
        Just(BinaryOp::Lte),
        Just(BinaryOp::Gt),
        Just(BinaryOp::Gte),
    ];
    let left = int_expr_strategy(schema, 1);
    let right = with_optional_null(int_expr_strategy(schema, 1));
    (op, left, right, any::<bool>())
        .prop_map(|(op, a, b, swap)| {
            let (lhs, rhs) = if swap { (b, a) } else { (a, b) };
            ScalarExpression::Binary { op, left: Box::new(lhs), right: Box::new(rhs) }
        })
        .boxed()
}

fn equality_comparison_strategy(schema: &OutputSchema) -> BoxedStrategy<ScalarExpression> {
    let eq_op = prop_oneof![Just(BinaryOp::Eq), Just(BinaryOp::Neq)];
    let int_pair = (int_expr_strategy(schema, 1), with_optional_null(int_expr_strategy(schema, 1)));
    let text_pair = (text_expr_strategy(schema), with_optional_null(text_expr_strategy(schema)));
    let bool_pair = (bool_leaf_strategy(schema), with_optional_null(bool_leaf_strategy(schema)));
    let pair = prop_oneof![3 => int_pair, 2 => text_pair, 2 => bool_pair];
    (eq_op, pair, any::<bool>())
        .prop_map(|(op, (a, b), swap)| {
            let (lhs, rhs) = if swap { (b, a) } else { (a, b) };
            ScalarExpression::Binary { op, left: Box::new(lhs), right: Box::new(rhs) }
        })
        .boxed()
}

fn null_check_strategy(schema: &OutputSchema) -> BoxedStrategy<ScalarExpression> {
    let op = prop_oneof![Just(UnaryOp::IsNull), Just(UnaryOp::IsNotNull)];
    let cols = col_ref_choices(schema, None);
    let target = prop_oneof![
        4 => select(cols).prop_map(ScalarExpression::Column),
        1 => int_expr_strategy(schema, 1),
        1 => Just(ScalarExpression::Literal(Literal::Null)),
    ];
    (op, target).prop_map(|(op, expr)| ScalarExpression::Unary { op, expr: Box::new(expr) }).boxed()
}

fn join_on_strategy(
    left_schema: &OutputSchema,
    right_schema: &OutputSchema,
    combined: &OutputSchema,
) -> BoxedStrategy<ScalarExpression> {
    let cross_pred = cross_table_predicate_strategy(left_schema, right_schema, combined);
    let general = predicate_strategy(combined, 1);
    let and_pred = (cross_pred.clone(), general.clone()).prop_map(|(left, right)| {
        ScalarExpression::Binary { op: BinaryOp::And, left: Box::new(left), right: Box::new(right) }
    });
    let or_pred = (cross_pred.clone(), general.clone()).prop_map(|(left, right)| {
        ScalarExpression::Binary { op: BinaryOp::Or, left: Box::new(left), right: Box::new(right) }
    });
    prop_oneof![
        3 => cross_pred,
        2 => and_pred,
        1 => or_pred,
        1 => general,
    ]
    .boxed()
}

fn cross_table_predicate_strategy(
    left_schema: &OutputSchema,
    right_schema: &OutputSchema,
    combined: &OutputSchema,
) -> BoxedStrategy<ScalarExpression> {
    let mut eq_pairs = Vec::new();
    let mut int_pairs = Vec::new();
    for l_col in &left_schema.columns {
        for r_col in &right_schema.columns {
            if l_col.ty != r_col.ty {
                continue;
            }
            let l_ref = column_ref_for(combined, l_col, RefStyle::Qualified);
            let r_ref = column_ref_for(combined, r_col, RefStyle::Qualified);
            eq_pairs.push((l_ref.clone(), r_ref.clone()));
            if l_col.ty == SqlType::Int {
                int_pairs.push((l_ref, r_ref));
            }
        }
    }
    let eq_op = prop_oneof![3 => Just(BinaryOp::Eq), 1 => Just(BinaryOp::Neq)];
    let eq_expr = (eq_op, select(eq_pairs)).prop_map(|(op, (l, r))| ScalarExpression::Binary {
        op,
        left: Box::new(ScalarExpression::Column(l)),
        right: Box::new(ScalarExpression::Column(r)),
    });
    let ord_op = prop_oneof![
        Just(BinaryOp::Lt),
        Just(BinaryOp::Lte),
        Just(BinaryOp::Gt),
        Just(BinaryOp::Gte),
    ];
    let ord_expr = (ord_op, select(int_pairs)).prop_map(|(op, (l, r))| ScalarExpression::Binary {
        op,
        left: Box::new(ScalarExpression::Column(l)),
        right: Box::new(ScalarExpression::Column(r)),
    });
    prop_oneof![3 => eq_expr, 1 => ord_expr].boxed()
}

fn laws_strategy(catalog: &Catalog, output: &OutputSchema) -> BoxedStrategy<Vec<Law>> {
    let unique_law = unique_law_strategy(output);
    let not_null_law = not_null_law_strategy(output);
    let preserves_sums = preserves_sum_law_candidates(catalog, output);
    let one_law = if preserves_sums.is_empty() {
        prop_oneof![2 => unique_law, 2 => not_null_law].boxed()
    } else {
        prop_oneof![2 => unique_law, 2 => not_null_law, 2 => select(preserves_sums)].boxed()
    };
    vec(one_law, 1..=2).prop_map(dedup_ordered).boxed()
}

fn unique_law_strategy(output: &OutputSchema) -> BoxedStrategy<Law> {
    let mut singles = Vec::new();
    let mut pairs = Vec::new();
    for (i, first) in output.columns.iter().enumerate() {
        for nulls_distinct in [false, true] {
            singles.push(Law::Unique { columns: vec![first.name.clone()], nulls_distinct });
        }
        for second in output.columns.iter().skip(i + 1) {
            for nulls_distinct in [false, true] {
                pairs.push(Law::Unique {
                    columns: vec![first.name.clone(), second.name.clone()],
                    nulls_distinct,
                });
            }
        }
    }
    if pairs.is_empty() {
        select(singles).boxed()
    } else {
        prop_oneof![1 => select(singles), 1 => select(pairs)].boxed()
    }
}

fn not_null_law_strategy(output: &OutputSchema) -> BoxedStrategy<Law> {
    let candidates: Vec<Law> =
        output.columns.iter().map(|col| Law::NotNull { column: col.name.clone() }).collect();
    select(candidates).boxed()
}

fn preserves_sum_law_candidates(catalog: &Catalog, output: &OutputSchema) -> Vec<Law> {
    let output_int_cols: Vec<&ColumnName> =
        output.columns.iter().filter(|col| col.ty == SqlType::Int).map(|col| &col.name).collect();
    let mut out = Vec::new();
    for (table_name, table) in &catalog.tables {
        for input_col in &table.columns {
            if input_col.ty != SqlType::Int {
                continue;
            }
            for &output_col in &output_int_cols {
                out.push(Law::PreservesSum {
                    input_table: table_name.clone(),
                    input_column: input_col.name.clone(),
                    output_column: output_col.clone(),
                });
            }
        }
    }
    out
}
