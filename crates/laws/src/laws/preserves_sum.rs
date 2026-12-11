use sqlws_ir::{
    CellValue, ColumnName, IrError, LawName, Numeric, Probe, SqlType, TableName, TypeContext,
};

use crate::call::{Args, Call, Value};
use crate::example::{Example, ExampleTable};
use crate::host::TableRef;
use crate::law::{Law, LawDoc, LawError};
use crate::params::{Param, Params, SubjectFields};
use crate::relation::Relation;
use crate::shared::options::by::{By, candidate_keys};
use crate::shared::options::filtered::Filtered;
use crate::shared::totals::{Compare, InputSide, Measure, Totals, summable};
use crate::shared::world::{World, WorldError};
use crate::site::Site;

#[derive(Debug, Clone)]
pub(crate) struct PreservesSum {
    totals: Totals,
}

impl Law for PreservesSum {
    const DOC: LawDoc = LawDoc {
        name: "preserves_sum",
        meaning: "`COALESCE(SUM(input_table.input_column), 0) = COALESCE(SUM(output_column), 0)` where the input side sums the raw base table. With `by = (in_key -> out_key)` (or `by = key`, or several pairs), the equality holds per key group; `NULL` keys form one group and a missing group reads as `0`. Unqualified `input_table.input_column` resolves through `[session].search_path`; `input_schema.input_table.input_column` binds directly (double-quoted identifiers supported; 4-part catalog-qualified names exit `2`). Each summed column must be `int` or `numeric`, in any combination; an `int` total is compared as `numeric` against a `numeric` one.",
    };
    const PARAMS: Params = Params {
        positional: &[Param::Arrow(
            &Param::TableColumn {
                table: "input_table",
                schema: "input_schema",
                column: "input_column",
            },
            &Param::Column("output_column"),
        )],
        options: &[Param::KeyMap("by")],
        subject: SubjectFields::OUTPUT,
    };

    fn bind(args: &mut Args<'_>, site: &Site<'_>) -> Result<Self, LawError> {
        let input = args.table("input_table", "input_schema")?;
        let input_column = args.column("input_column")?;
        let output_column = args.column("output_column")?;
        let by = args.key_map("by")?;
        let rows = site.host.relation(&input)?;
        let input_measure =
            Measure::sum(&rows, input_column, not_summable(TypeContext::PreservesSumInputColumn))?;
        let output_measure = Measure::sum(
            site.subject,
            output_column,
            not_summable(TypeContext::PreservesSumOutputColumn),
        )?;
        let by = By::bind(&law(), &rows, site.subject, by)?;
        let input = InputSide { table: input, filter: Filtered::default(), measure: input_measure };
        let totals = Totals::bind(site, input, output_measure, by, Compare::Equal)?;
        Ok(Self { totals })
    }

    fn probes(&self, site: &Site<'_>) -> Result<Vec<Probe>, LawError> {
        self.totals.probes(site)
    }

    fn holds(&self, world: &World<'_>) -> Result<bool, WorldError> {
        self.totals.holds(world)
    }

    fn candidates(site: &Site<'_>) -> Vec<Call> {
        let inputs = input_columns(site);
        let ungrouped =
            site.subject.columns().columns.iter().filter(|output| summable(output.ty)).flat_map(
                |output| inputs.iter().map(|(table, input)| candidate(table, input, &output.name)),
            );
        ungrouped.chain(keyed_candidates(site)).collect()
    }

    fn examples() -> Vec<Example> {
        let mut examples = vec![
            example("both_empty", &[], whole(&[]), true),
            example("empty_output_zero_input", &[Some(0)], whole(&[]), true),
            example("empty_output", &[Some(5)], whole(&[]), false),
            example("null_cells_are_skipped", &[Some(5), None], whole(&[Some(5), None]), true),
            example("all_null_reads_as_zero", &[None], whole(&[Some(0)]), true),
            example("duplicate_rows", &[Some(2), Some(2)], whole(&[Some(4)]), true),
            example("lost_row", &[Some(2), Some(2)], whole(&[Some(2)]), false),
        ];
        examples.extend(int_against_numeric());
        examples.extend(by_customer_examples());
        examples.extend(by_two_keys_examples());
        examples.extend(by_numeric_key_examples().into_iter().flatten());
        examples
    }
}

fn not_summable(context: TypeContext) -> impl FnOnce(SqlType) -> LawError {
    move |actual| LawError::Ir(IrError::TypeMismatch { expected: SqlType::Int, actual, context })
}

fn input_columns(site: &Site<'_>) -> Vec<(TableName, ColumnName)> {
    site.tables()
        .into_iter()
        .filter_map(|table| {
            let columns = site.host.relation(&TableRef::of(&table)).ok()?.columns().columns.clone();
            Some(
                columns
                    .into_iter()
                    .filter(|column| summable(column.ty))
                    .map(move |column| (table.clone(), column.name)),
            )
        })
        .flatten()
        .collect()
}

fn candidate(table: &TableName, input: &ColumnName, output: &ColumnName) -> Call {
    call()
        .with("input_table", Value::Table(table.name().clone()))
        .with("input_schema", Value::Schema(table.schema().clone()))
        .with("input_column", Value::Column(input.clone()))
        .with("output_column", Value::Column(output.clone()))
}

fn keyed_candidates(site: &Site<'_>) -> Vec<Call> {
    let Some(output) = first_summable(site.subject) else {
        return Vec::new();
    };
    site.tables()
        .into_iter()
        .flat_map(|table| {
            let Ok(rows) = site.host.relation(&TableRef::of(&table)) else {
                return Vec::new();
            };
            let Some(input) = first_summable(&rows) else {
                return Vec::new();
            };
            candidate_keys(&rows, site.subject)
                .into_iter()
                .map(|keys| candidate(&table, &input, &output).with("by", Value::Pairs(keys)))
                .collect()
        })
        .collect()
}

fn first_summable(rows: &Relation<'_>) -> Option<ColumnName> {
    let first = rows.columns().columns.iter().find(|column| summable(column.ty))?;
    Some(first.name.clone())
}

fn call() -> Call {
    Call::new(law())
}

fn law() -> LawName {
    LawName::new(PreservesSum::DOC.name)
}

fn int_against_numeric() -> Option<Example> {
    let half = CellValue::Numeric(Numeric::parse_output("1.5").ok()?);
    Some(example("int_against_numeric", &[Some(3)], vec![half.clone(), half], true))
}

fn whole(totals: &[Option<i64>]) -> Vec<CellValue> {
    totals
        .iter()
        .map(|total| {
            total.map_or(CellValue::Null, |units| CellValue::Numeric(Numeric::from_i64(units)))
        })
        .collect()
}

fn example(
    name: &'static str,
    amounts: &[Option<i128>],
    totals: Vec<CellValue>,
    holds: bool,
) -> Example {
    let amounts = amounts.iter().map(|amount| vec![amount.map_or(CellValue::Null, CellValue::Int)]);
    let orders = ExampleTable::public("orders", &[("amount", SqlType::Int)], amounts.collect());
    let totals = totals.into_iter().map(|total| vec![total]).collect();
    let out = ExampleTable::public("out", &[("total", SqlType::Numeric)], totals);
    Example {
        name,
        subject: out.name.clone(),
        tables: vec![orders, out],
        call: call()
            .with("input_table", Value::table("orders"))
            .with("input_column", Value::column("amount"))
            .with("output_column", Value::column("total")),
        query: None,
        holds,
    }
}

struct KeyedSite {
    orders: &'static [(&'static str, SqlType)],
    out: &'static [(&'static str, SqlType)],
    by: &'static [(&'static str, &'static str)],
}

const BY_CUSTOMER: KeyedSite = KeyedSite {
    orders: &[("customer_id", SqlType::Text), ("amount", SqlType::Int)],
    out: &[("cust", SqlType::Text), ("total", SqlType::Numeric)],
    by: &[("customer_id", "cust")],
};

const BY_TWO_KEYS: KeyedSite = KeyedSite {
    orders: &[("a", SqlType::Int), ("b", SqlType::Text), ("amount", SqlType::Int)],
    out: &[("x", SqlType::Int), ("y", SqlType::Text), ("total", SqlType::Int)],
    by: &[("a", "x"), ("b", "y")],
};

const BY_NUMERIC_KEY: KeyedSite = KeyedSite {
    orders: &[("k", SqlType::Int), ("amount", SqlType::Int)],
    out: &[("k", SqlType::Numeric), ("total", SqlType::Int)],
    by: &[("k", "k")],
};

fn by_customer_examples() -> Vec<Example> {
    let site = &BY_CUSTOMER;
    let (a, b, null) = (text("a"), text("b"), CellValue::Null);
    vec![
        keyed_example("by_both_empty", site, vec![], vec![], true),
        keyed_example(
            "by_matching_keys",
            site,
            vec![vec![a.clone(), int(2)], vec![a.clone(), int(3)], vec![b.clone(), null.clone()]],
            vec![vec![a.clone(), numeric(5)], vec![b.clone(), numeric(0)]],
            true,
        ),
        keyed_example(
            "by_null_key_matches",
            site,
            vec![vec![null.clone(), int(4)], vec![null.clone(), int(1)]],
            vec![vec![null.clone(), numeric(5)]],
            true,
        ),
        keyed_example(
            "by_null_key_only_in_input",
            site,
            vec![vec![null.clone(), int(4)]],
            vec![],
            false,
        ),
        keyed_example(
            "by_null_key_only_in_output",
            site,
            vec![],
            vec![vec![null.clone(), numeric(4)]],
            false,
        ),
        keyed_example("by_lost_key", site, vec![vec![a.clone(), int(5)]], vec![], false),
        keyed_example("by_extra_key", site, vec![], vec![vec![a.clone(), numeric(5)]], false),
        keyed_example(
            "by_extra_zero_key",
            site,
            vec![],
            vec![vec![a, numeric(0)], vec![b, null]],
            true,
        ),
    ]
}

fn by_two_keys_examples() -> Vec<Example> {
    let site = &BY_TWO_KEYS;
    let row = |key: Option<i128>, label: &str, amount: i128| {
        vec![key.map_or(CellValue::Null, int), text(label), int(amount)]
    };
    vec![
        keyed_example(
            "by_two_keys_match",
            site,
            vec![row(Some(1), "u", 3), row(Some(1), "v", 4), row(None, "u", 2)],
            vec![row(Some(1), "u", 3), row(Some(1), "v", 4), row(None, "u", 2)],
            true,
        ),
        keyed_example(
            "by_two_keys_mismatch",
            site,
            vec![row(Some(1), "u", 3), row(Some(2), "v", 4)],
            vec![row(Some(1), "v", 3), row(Some(2), "u", 4)],
            false,
        ),
    ]
}

fn by_numeric_key_examples() -> Option<Vec<Example>> {
    let site = &BY_NUMERIC_KEY;
    let two_and_a_half = CellValue::Numeric(Numeric::parse_output("2.5").ok()?);
    let orders = vec![vec![int(2), int(5)]];
    Some(vec![
        keyed_example(
            "by_int_and_numeric_keys_match",
            site,
            orders.clone(),
            vec![vec![numeric(2), int(5)]],
            true,
        ),
        keyed_example(
            "by_int_and_numeric_keys_differ",
            site,
            orders,
            vec![vec![two_and_a_half, int(5)]],
            false,
        ),
    ])
}

fn keyed_example(
    name: &'static str,
    site: &KeyedSite,
    orders: Vec<Vec<CellValue>>,
    out: Vec<Vec<CellValue>>,
    holds: bool,
) -> Example {
    let orders = ExampleTable::public("orders", site.orders, orders);
    let out = ExampleTable::public("out", site.out, out);
    Example {
        name,
        subject: out.name.clone(),
        tables: vec![orders, out],
        call: call()
            .with("input_table", Value::table("orders"))
            .with("input_column", Value::column("amount"))
            .with("output_column", Value::column("total"))
            .with("by", Value::pairs(site.by)),
        query: None,
        holds,
    }
}

fn text(value: &str) -> CellValue {
    CellValue::Text(value.to_owned())
}

const fn int(value: i128) -> CellValue {
    CellValue::Int(value)
}

fn numeric(units: i64) -> CellValue {
    CellValue::Numeric(Numeric::from_i64(units))
}
