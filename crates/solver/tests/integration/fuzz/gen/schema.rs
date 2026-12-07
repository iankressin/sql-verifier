use proptest::collection::vec;
use proptest::option::of;
use proptest::prelude::{BoxedStrategy, Just, Strategy, any};
use proptest::prop_oneof;
use proptest::sample::select;
use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, Law, NumericTypmod, OutputSchema, SqlType, TableName,
    TableSchema,
};

use super::{dedup_ordered, single_and_pair_subsets, weighted_union};

const MAX_FUZZ_NUMERIC_PRECISION: i16 = 12;

#[derive(Clone, Debug)]
pub(super) struct JoinSetup {
    pub(super) catalog: Catalog,
    pub(super) right_table: TableName,
}

fn sql_type_strategy() -> BoxedStrategy<SqlType> {
    prop_oneof![
        2 => Just(SqlType::Int),
        2 => Just(SqlType::Bool),
        2 => Just(SqlType::Text),
        1 => Just(SqlType::Date),
        1 => Just(SqlType::Timestamp),
        1 => Just(SqlType::TimestampTz),
        1 => Just(SqlType::Opaque),
    ]
    .boxed()
}

fn column_type_strategy() -> BoxedStrategy<(SqlType, Option<NumericTypmod>)> {
    let numeric = of(numeric_typmod_strategy()).prop_map(|typmod| (SqlType::Numeric, typmod));
    prop_oneof![
        9 => sql_type_strategy().prop_map(|ty| (ty, None)),
        3 => numeric,
    ]
    .boxed()
}

fn numeric_typmod_strategy() -> BoxedStrategy<NumericTypmod> {
    (1_i16..=MAX_FUZZ_NUMERIC_PRECISION)
        .prop_flat_map(|precision| (Just(precision), 0..=precision))
        .prop_filter_map("valid numeric typmod", |(precision, scale)| {
            NumericTypmod::new(u16::try_from(precision).ok()?, scale).ok()
        })
        .boxed()
}

fn column_def_strategy(
    name: &'static str,
    fixed_type: Option<SqlType>,
) -> BoxedStrategy<ColumnDef> {
    let column_type = match fixed_type {
        Some(ty) => Just((ty, None)).boxed(),
        None => column_type_strategy(),
    };
    (column_type, any::<bool>())
        .prop_map(move |((ty, numeric_typmod), nullable)| ColumnDef {
            name: ColumnName::new(name),
            ty,
            nullable,
            numeric_typmod,
        })
        .boxed()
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
            (TableName::public(table_name), TableSchema { columns })
        })
        .boxed()
}

fn catalog_from_tables(tables: Vec<(TableName, TableSchema)>) -> Catalog {
    Catalog { tables: tables.into_iter().collect() }
}

pub(super) fn single_table_catalog_strategy() -> BoxedStrategy<Catalog> {
    table_schema_strategy("t0", "c1", "c2").prop_map(|t0| catalog_from_tables(vec![t0])).boxed()
}

pub(super) fn join_setup_strategy() -> BoxedStrategy<JoinSetup> {
    let two_table =
        (table_schema_strategy("t0", "c1", "c2"), table_schema_strategy("t1", "d1", "d2"))
            .prop_map(|(t0, t1)| JoinSetup {
                catalog: catalog_from_tables(vec![t0, t1]),
                right_table: TableName::public("t1"),
            });
    let self_join = single_table_catalog_strategy()
        .prop_map(|catalog| JoinSetup { catalog, right_table: TableName::public("t0") });
    prop_oneof![3 => two_table, 1 => self_join].boxed()
}

pub(super) fn axioms_strategy(catalog: &Catalog) -> BoxedStrategy<Vec<Axiom>> {
    let not_nulls = not_null_axiom_candidates(catalog);
    let (unique_singles, unique_pairs) = unique_axiom_candidates(catalog);
    let fks = foreign_key_axiom_candidates(catalog);
    let mut arms = vec![
        (2, select(not_nulls).boxed()),
        (2, select(unique_singles).boxed()),
        (2, select(unique_pairs).boxed()),
    ];
    if !fks.is_empty() {
        arms.push((2, select(fks).boxed()));
    }
    vec(weighted_union(arms), 0..=3).prop_map(dedup_ordered).boxed()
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

fn unique_axiom_candidates(catalog: &Catalog) -> (Vec<Axiom>, Vec<Axiom>) {
    let mut singles = Vec::new();
    let mut pairs = Vec::new();
    for (table_name, table) in &catalog.tables {
        let col_names: Vec<ColumnName> = table.columns.iter().map(|col| col.name.clone()).collect();
        let (single_cols, pair_cols) = single_and_pair_subsets(&col_names, |_, _| true);
        push_unique_axioms(table_name, single_cols, &mut singles);
        push_unique_axioms(table_name, pair_cols, &mut pairs);
    }
    (singles, pairs)
}

fn push_unique_axioms(table_name: &TableName, subsets: Vec<Vec<ColumnName>>, out: &mut Vec<Axiom>) {
    for columns in subsets {
        for nulls_distinct in [false, true] {
            out.push(Axiom::Unique {
                table: table_name.clone(),
                columns: columns.clone(),
                nulls_distinct,
            });
        }
    }
}

fn foreign_key_axiom_candidates(catalog: &Catalog) -> Vec<Axiom> {
    let t0_name = TableName::public("t0");
    let t1_name = TableName::public("t1");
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

pub(super) fn laws_strategy(catalog: &Catalog, output: &OutputSchema) -> BoxedStrategy<Vec<Law>> {
    let preserves_sums = preserves_sum_law_candidates(catalog, output);
    let mut arms = vec![(2, unique_law_strategy(output)), (2, not_null_law_strategy(output))];
    if !preserves_sums.is_empty() {
        arms.push((2, select(preserves_sums).boxed()));
    }
    vec(weighted_union(arms), 1..=2).prop_map(dedup_ordered).boxed()
}

fn unique_law_strategy(output: &OutputSchema) -> BoxedStrategy<Law> {
    let col_names: Vec<ColumnName> = output.columns.iter().map(|col| col.name.clone()).collect();
    let (single_cols, pair_cols) = single_and_pair_subsets(&col_names, |_, _| true);
    let singles = expand_unique_laws(single_cols);
    let pairs = expand_unique_laws(pair_cols);
    let mut arms = vec![(1, select(singles).boxed())];
    if !pairs.is_empty() {
        arms.push((1, select(pairs).boxed()));
    }
    weighted_union(arms)
}

fn expand_unique_laws(subsets: Vec<Vec<ColumnName>>) -> Vec<Law> {
    let mut out = Vec::with_capacity(subsets.len() * 2);
    for columns in subsets {
        for nulls_distinct in [false, true] {
            out.push(Law::Unique { columns: columns.clone(), nulls_distinct });
        }
    }
    out
}

fn not_null_law_strategy(output: &OutputSchema) -> BoxedStrategy<Law> {
    let candidates: Vec<Law> =
        output.columns.iter().map(|col| Law::NotNull { column: col.name.clone() }).collect();
    select(candidates).boxed()
}

const fn is_summable(ty: SqlType) -> bool {
    match ty {
        SqlType::Int | SqlType::Numeric => true,
        SqlType::Bool
        | SqlType::Text
        | SqlType::Date
        | SqlType::Timestamp
        | SqlType::TimestampTz
        | SqlType::Opaque => false,
    }
}

fn preserves_sum_law_candidates(catalog: &Catalog, output: &OutputSchema) -> Vec<Law> {
    let output_summable_cols: Vec<&ColumnName> =
        output.columns.iter().filter(|col| is_summable(col.ty)).map(|col| &col.name).collect();
    let mut out = Vec::new();
    for (table_name, table) in &catalog.tables {
        for input_col in &table.columns {
            if !is_summable(input_col.ty) {
                continue;
            }
            for &output_col in &output_summable_cols {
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
