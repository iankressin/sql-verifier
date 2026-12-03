use std::collections::{BTreeMap, BTreeSet};

use sqlws_ir::{
    Axiom, CellValue, ColumnDef, ColumnName, Row, SqlType, TableInstance, TableName, TableSchema,
    VerificationSpec,
};

const INT_DOMAIN: [i128; 5] = [-2, -1, 0, 1, 2];
const BOOL_DOMAIN: [bool; 2] = [false, true];
const TEXT_DOMAIN: [&str; 3] = ["a", "b", "s0"];
const NULL_DENOMINATOR: u64 = 4;
const ATTEMPTS_PER_TARGET: usize = 10;

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn gen_range_usize(&mut self, upper_exclusive: usize) -> usize {
        if upper_exclusive <= 1 {
            return 0;
        }
        let upper = u64::try_from(upper_exclusive).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % upper).unwrap_or(0)
    }

    fn gen_inclusive_usize(&mut self, max_inclusive: usize) -> usize {
        match max_inclusive.checked_add(1) {
            Some(upper) => self.gen_range_usize(upper),
            None => usize::try_from(self.next_u64()).unwrap_or(0),
        }
    }

    fn one_in(&mut self, denominator: u64) -> bool {
        if denominator <= 1 {
            return true;
        }
        self.next_u64().is_multiple_of(denominator)
    }

    fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        let index = self.gen_range_usize(items.len());
        items.get(index)
    }
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct ForeignKeyTarget {
    parent_table: TableName,
    parent_column: ColumnName,
}

struct SamplingPlan {
    table_order: Vec<TableName>,
    not_null_columns: BTreeMap<TableName, BTreeSet<ColumnName>>,
    foreign_keys: BTreeMap<TableName, BTreeMap<ColumnName, BTreeSet<ForeignKeyTarget>>>,
}

impl SamplingPlan {
    fn has_not_null_axiom(&self, table: &TableName, column: &ColumnName) -> bool {
        self.not_null_columns.get(table).is_some_and(|columns| columns.contains(column))
    }

    fn foreign_key_targets(
        &self,
        table: &TableName,
        column: &ColumnName,
    ) -> Option<&BTreeSet<ForeignKeyTarget>> {
        self.foreign_keys
            .get(table)
            .and_then(|columns| columns.get(column))
            .filter(|targets| !targets.is_empty())
    }
}

struct DependencyGraph {
    dependents: BTreeMap<TableName, BTreeSet<TableName>>,
    in_degree: BTreeMap<TableName, usize>,
}

impl DependencyGraph {
    fn new(spec: &VerificationSpec) -> Self {
        let mut dependents = BTreeMap::new();
        let mut in_degree = BTreeMap::new();
        for table in spec.catalog.tables.keys() {
            dependents.insert(table.clone(), BTreeSet::new());
            in_degree.insert(table.clone(), 0);
        }
        let mut graph = Self { dependents, in_degree };
        for axiom in &spec.axioms {
            graph.add_axiom_edge(axiom, spec);
        }
        graph
    }

    fn add_axiom_edge(&mut self, axiom: &Axiom, spec: &VerificationSpec) {
        match axiom {
            Axiom::ForeignKey { child_table, parent_table, child_column: _, parent_column: _ } => {
                if child_table == parent_table {
                    return;
                }
                if !spec.catalog.tables.contains_key(child_table)
                    || !spec.catalog.tables.contains_key(parent_table)
                {
                    return;
                }
                let inserted = self
                    .dependents
                    .entry(parent_table.clone())
                    .or_default()
                    .insert(child_table.clone());
                if inserted && let Some(degree) = self.in_degree.get_mut(child_table) {
                    *degree = degree.saturating_add(1);
                }
            }
            Axiom::Unique { .. } | Axiom::NotNull { .. } => {}
        }
    }

    fn initial_ready(&self) -> BTreeSet<TableName> {
        self.in_degree
            .iter()
            .filter(|(_, degree)| **degree == 0)
            .map(|(table, _)| table.clone())
            .collect()
    }

    fn next_table(
        &self,
        ready: &mut BTreeSet<TableName>,
        placed: &BTreeSet<TableName>,
    ) -> Option<TableName> {
        if let Some(table) = ready.pop_first() {
            return Some(table);
        }
        self.in_degree.keys().find(|table| !placed.contains(*table)).cloned()
    }

    fn release_dependents(
        &mut self,
        parent: &TableName,
        placed: &BTreeSet<TableName>,
        ready: &mut BTreeSet<TableName>,
    ) {
        let Some(children) = self.dependents.get(parent) else {
            return;
        };
        for child in children {
            if placed.contains(child) {
                continue;
            }
            let Some(degree) = self.in_degree.get_mut(child) else {
                continue;
            };
            *degree = degree.saturating_sub(1);
            if *degree == 0 {
                ready.insert(child.clone());
            }
        }
    }
}

enum ColumnSource {
    AlwaysNull,
    ForeignKeyPool { values: Vec<CellValue>, nullable: bool },
    Unconstrained { ty: SqlType, nullable: bool },
}

#[must_use]
pub fn sample_valid_datasets(
    spec: &VerificationSpec,
    bound: usize,
    seed: u64,
    target_count: usize,
) -> Vec<BTreeMap<TableName, TableInstance>> {
    if target_count == 0 {
        return Vec::new();
    }
    let mut accepted = Vec::new();
    let mut accepted_set = BTreeSet::new();

    let empty = empty_dataset(spec);
    if crate::oracle::check_schema_and_axioms(spec, &empty).is_ok() {
        accepted_set.insert(empty.clone());
        accepted.push(empty);
    }
    if accepted.len() >= target_count {
        return accepted;
    }

    let plan = build_sampling_plan(spec);
    let max_attempts = target_count.saturating_mul(ATTEMPTS_PER_TARGET);
    let mut rng = SplitMix64::new(seed);

    for _ in 0..max_attempts {
        if accepted.len() >= target_count {
            break;
        }
        let candidate = generate_dataset(spec, &plan, bound, &mut rng);
        if accepted_set.contains(&candidate) {
            continue;
        }
        if crate::oracle::check_schema_and_axioms(spec, &candidate).is_ok() {
            accepted_set.insert(candidate.clone());
            accepted.push(candidate);
        }
    }
    accepted
}

fn empty_dataset(spec: &VerificationSpec) -> BTreeMap<TableName, TableInstance> {
    spec.catalog
        .tables
        .iter()
        .map(|(table_name, schema)| {
            (
                table_name.clone(),
                TableInstance { columns: schema_column_names(schema), rows: Vec::new() },
            )
        })
        .collect()
}

fn schema_column_names(schema: &TableSchema) -> Vec<ColumnName> {
    schema.columns.iter().map(|column| column.name.clone()).collect()
}

fn build_sampling_plan(spec: &VerificationSpec) -> SamplingPlan {
    let table_order = topological_table_order(spec);
    let mut not_null_columns: BTreeMap<TableName, BTreeSet<ColumnName>> = BTreeMap::new();
    let mut foreign_keys: BTreeMap<TableName, BTreeMap<ColumnName, BTreeSet<ForeignKeyTarget>>> =
        BTreeMap::new();

    for axiom in &spec.axioms {
        match axiom {
            Axiom::NotNull { table, column } => {
                not_null_columns.entry(table.clone()).or_default().insert(column.clone());
            }
            Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
                if child_table == parent_table {
                    continue;
                }
                let target = ForeignKeyTarget {
                    parent_table: parent_table.clone(),
                    parent_column: parent_column.clone(),
                };
                foreign_keys
                    .entry(child_table.clone())
                    .or_default()
                    .entry(child_column.clone())
                    .or_default()
                    .insert(target);
            }
            Axiom::Unique { .. } => {}
        }
    }

    SamplingPlan { table_order, not_null_columns, foreign_keys }
}

fn topological_table_order(spec: &VerificationSpec) -> Vec<TableName> {
    let mut graph = DependencyGraph::new(spec);
    let mut ready = graph.initial_ready();
    let mut placed = BTreeSet::new();
    let mut ordered = Vec::with_capacity(spec.catalog.tables.len());

    while let Some(table) = graph.next_table(&mut ready, &placed) {
        if !placed.insert(table.clone()) {
            continue;
        }
        ordered.push(table.clone());
        graph.release_dependents(&table, &placed, &mut ready);
    }
    ordered
}

fn generate_dataset(
    spec: &VerificationSpec,
    plan: &SamplingPlan,
    bound: usize,
    rng: &mut SplitMix64,
) -> BTreeMap<TableName, TableInstance> {
    let mut generated = BTreeMap::new();
    for table_name in &plan.table_order {
        let Some(schema) = spec.catalog.table(table_name) else {
            continue;
        };
        let instance = generate_table_instance(schema, plan, &generated, bound, rng);
        generated.insert(table_name.clone(), instance);
    }
    generated
}

fn generate_table_instance(
    schema: &TableSchema,
    plan: &SamplingPlan,
    generated: &BTreeMap<TableName, TableInstance>,
    bound: usize,
    rng: &mut SplitMix64,
) -> TableInstance {
    let columns = schema_column_names(schema);
    let row_count = rng.gen_inclusive_usize(bound);
    if row_count == 0 {
        return TableInstance { columns, rows: Vec::new() };
    }
    let Some(sources) = build_column_sources(schema, plan, generated) else {
        return TableInstance { columns, rows: Vec::new() };
    };
    let mut rows = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        rows.push(generate_row(&sources, rng));
    }
    TableInstance { columns, rows }
}

fn build_column_sources(
    schema: &TableSchema,
    plan: &SamplingPlan,
    generated: &BTreeMap<TableName, TableInstance>,
) -> Option<Vec<(ColumnName, ColumnSource)>> {
    let mut sources = Vec::with_capacity(schema.columns.len());
    for column in &schema.columns {
        let source = resolve_column_source(&schema.name, column, plan, generated)?;
        sources.push((column.name.clone(), source));
    }
    Some(sources)
}

fn resolve_column_source(
    table: &TableName,
    column: &ColumnDef,
    plan: &SamplingPlan,
    generated: &BTreeMap<TableName, TableInstance>,
) -> Option<ColumnSource> {
    let nullable = column.nullable && !plan.has_not_null_axiom(table, &column.name);
    let Some(targets) = plan.foreign_key_targets(table, &column.name) else {
        return Some(ColumnSource::Unconstrained { ty: column.ty, nullable });
    };
    let pool = intersect_parent_pools(targets, generated);
    if pool.is_empty() {
        return nullable.then_some(ColumnSource::AlwaysNull);
    }
    Some(ColumnSource::ForeignKeyPool { values: pool, nullable })
}

fn intersect_parent_pools(
    targets: &BTreeSet<ForeignKeyTarget>,
    generated: &BTreeMap<TableName, TableInstance>,
) -> Vec<CellValue> {
    let mut iter = targets.iter();
    let Some(first) = iter.next() else {
        return Vec::new();
    };
    let mut pool = collect_non_null_column_values(first, generated);
    for target in iter {
        if pool.is_empty() {
            break;
        }
        let next_values = collect_non_null_column_values(target, generated);
        pool.retain(|value| next_values.contains(value));
    }
    pool.into_iter().collect()
}

fn collect_non_null_column_values(
    target: &ForeignKeyTarget,
    generated: &BTreeMap<TableName, TableInstance>,
) -> BTreeSet<CellValue> {
    let mut values = BTreeSet::new();
    let Some(parent_instance) = generated.get(&target.parent_table) else {
        return values;
    };
    for row in &parent_instance.rows {
        if let Some(cell) = row.cells.get(&target.parent_column)
            && !is_null(cell)
        {
            values.insert(cell.clone());
        }
    }
    values
}

fn generate_row(sources: &[(ColumnName, ColumnSource)], rng: &mut SplitMix64) -> Row {
    let mut cells = BTreeMap::new();
    for (name, source) in sources {
        cells.insert(name.clone(), sample_cell(source, rng));
    }
    Row { cells }
}

fn sample_cell(source: &ColumnSource, rng: &mut SplitMix64) -> CellValue {
    match source {
        ColumnSource::AlwaysNull => CellValue::Null,
        ColumnSource::ForeignKeyPool { values, nullable } => {
            if *nullable && rng.one_in(NULL_DENOMINATOR) {
                return CellValue::Null;
            }
            rng.choose(values).cloned().unwrap_or(CellValue::Null)
        }
        ColumnSource::Unconstrained { ty, nullable } => {
            if *nullable && rng.one_in(NULL_DENOMINATOR) {
                return CellValue::Null;
            }
            sample_unconstrained_value(*ty, rng)
        }
    }
}

fn sample_unconstrained_value(ty: SqlType, rng: &mut SplitMix64) -> CellValue {
    match ty {
        SqlType::Int => CellValue::Int(rng.choose(&INT_DOMAIN).copied().unwrap_or(0)),
        SqlType::Bool => CellValue::Bool(rng.choose(&BOOL_DOMAIN).copied().unwrap_or(false)),
        SqlType::Text => {
            CellValue::Text(rng.choose(&TEXT_DOMAIN).copied().unwrap_or("a").to_owned())
        }
    }
}

fn is_null(value: &CellValue) -> bool {
    match value {
        CellValue::Null => true,
        CellValue::Int(_) | CellValue::Bool(_) | CellValue::Text(_) => false,
    }
}
