use std::iter;

use sqlws_ir::{CellValue, ColumnName, LawName, Numeric, Probe, SqlType, TableName};

use crate::call::{Args, Call, Value};
use crate::example::{Example, ExampleTable, column, select_where};
use crate::law::{Law, LawDoc, LawError};
use crate::params::{Param, Params, SubjectFields};
use crate::shared::logic::{eq, int};
use crate::shared::options::by::By;
use crate::shared::options::filtered::Filtered;
use crate::shared::totals::{Compare, InputSide, Measure, Totals, summable};
use crate::shared::world::{World, WorldError};
use crate::site::Site;

#[derive(Debug, Clone)]
pub(crate) struct PreservesCount {
    totals: Totals,
}

impl Law for PreservesCount {
    const DOC: LawDoc = LawDoc {
        name: "preserves_count",
        meaning: "The output has as many rows as `input_table`. With `-> output_column`, `COALESCE(SUM(output_column), 0)` equals that row count instead; the column must be `int` or `numeric`. With `filtered = true`, only the `input_table` rows that pass the query's top-level `WHERE` conditions on `input_table` alone count; a condition that reads another table excuses nothing, and the query must read `input_table` once. `input_table` resolves like `preserves_sum`'s.",
    };
    const PARAMS: Params = Params {
        positional: &[Param::OptionalArrow(
            &Param::Table { table: "input_table", schema: "input_schema" },
            &Param::Column("output_column"),
        )],
        options: &[Param::Flag("filtered")],
        subject: SubjectFields::OUTPUT,
    };

    fn bind(args: &mut Args<'_>, site: &Site<'_>) -> Result<Self, LawError> {
        let table = args.table("input_table", "input_schema")?;
        let output_column = args.optional_column("output_column")?;
        let filtered = args.flag("filtered")?;
        let rows = site.host.relation(&table)?;
        let output = output_measure(site, output_column)?;
        let filter = Filtered::bind(&law(), site, &rows, filtered)?;
        let input = InputSide { table, filter, measure: Measure::Rows };
        let totals = Totals::bind(site, input, output, By::default(), Compare::Equal)?;
        Ok(Self { totals })
    }

    fn probes(&self, site: &Site<'_>) -> Result<Vec<Probe>, LawError> {
        self.totals.probes(site)
    }

    fn holds(&self, world: &World<'_>) -> Result<bool, WorldError> {
        self.totals.holds(world)
    }

    fn candidates(site: &Site<'_>) -> Vec<Call> {
        let outputs: Vec<ColumnName> = site
            .subject
            .columns()
            .columns
            .iter()
            .filter(|output| summable(output.ty))
            .map(|output| output.name.clone())
            .collect();
        site.tables()
            .iter()
            .flat_map(|table| {
                let rows = candidate(table);
                let sums = outputs.iter().map(move |output| {
                    candidate(table).with("output_column", Value::Column(output.clone()))
                });
                iter::once(rows).chain(sums)
            })
            .collect()
    }

    fn examples() -> Vec<Example> {
        let mut examples = vec![
            table_example("both_empty", &[], counts(&[]), counting(), true),
            table_example("one_row_each", &[1], counts(&[Some(7)]), counting(), true),
            table_example("duplicate_rows", &[1, 1], counts(&[None, None]), counting(), true),
            table_example("lost_row", &[1, 2], counts(&[Some(7)]), counting(), false),
            table_example("extra_row", &[1], counts(&[Some(7), Some(7)]), counting(), false),
            table_example(
                "sum_equals_rows",
                &[1, 1, 1],
                counts(&[Some(2), Some(1)]),
                summing(),
                true,
            ),
            table_example("null_sum_reads_as_zero", &[], counts(&[None]), summing(), true),
            table_example(
                "null_cell_is_skipped",
                &[1, 1],
                counts(&[Some(2), None]),
                summing(),
                true,
            ),
            table_example("sum_short_by_one", &[1, 1], counts(&[Some(1)]), summing(), false),
        ];
        examples.extend(numeric_sum());
        examples.extend([
            query_example(
                "filtered_skips_null_and_false",
                &[(1, Some(1)), (2, None), (3, Some(0))],
                &[1],
                filtered(counting()),
                true,
            ),
            query_example(
                "filtered_keeps_duplicates",
                &[(1, Some(1)), (1, Some(1))],
                &[1, 1],
                filtered(counting()),
                true,
            ),
            query_example("filtered_empty_table", &[], &[], filtered(counting()), true),
            query_example(
                "where_without_filtered",
                &[(1, Some(1)), (2, Some(0))],
                &[1],
                counting(),
                false,
            ),
        ]);
        examples
    }
}

fn law() -> LawName {
    LawName::new(PreservesCount::DOC.name)
}

fn output_measure(site: &Site<'_>, output_column: Option<ColumnName>) -> Result<Measure, LawError> {
    let Some(column) = output_column else {
        return Ok(Measure::Rows);
    };
    let not_summable =
        |actual| LawError::NotSummable { law: law(), column: column.clone(), actual };
    Measure::sum(site.subject, column.clone(), not_summable)
}

fn candidate(table: &TableName) -> Call {
    Call::new(law())
        .with("input_table", Value::Table(table.name().clone()))
        .with("input_schema", Value::Schema(table.schema().clone()))
}

fn counting() -> Call {
    Call::new(law()).with("input_table", Value::table("transactions"))
}

fn summing() -> Call {
    counting().with("output_column", Value::column("tx_count"))
}

fn filtered(call: Call) -> Call {
    call.with("filtered", Value::Flag(true))
}

fn counts(cells: &[Option<i128>]) -> ExampleTable {
    out(SqlType::Int, cells.iter().map(|cell| cell.map_or(CellValue::Null, CellValue::Int)))
}

fn out(ty: SqlType, cells: impl Iterator<Item = CellValue>) -> ExampleTable {
    ExampleTable::public("out", &[("tx_count", ty)], cells.map(|cell| vec![cell]).collect())
}

fn numeric_sum() -> Option<Example> {
    let half = CellValue::Numeric(Numeric::parse_output("1.5").ok()?);
    let out = out(SqlType::Numeric, [half.clone(), half].into_iter());
    Some(table_example("numeric_sum", &[1, 1, 1], out, summing(), true))
}

fn table_example(
    name: &'static str,
    statuses: &[i128],
    out: ExampleTable,
    call: Call,
    holds: bool,
) -> Example {
    let rows = statuses.iter().map(|status| vec![CellValue::Int(*status)]).collect();
    let transactions = ExampleTable::public("transactions", &[("status", SqlType::Int)], rows);
    Example {
        name,
        subject: out.name.clone(),
        tables: vec![transactions, out],
        query: None,
        call,
        holds,
    }
}

fn query_example(
    name: &'static str,
    transactions: &[(i128, Option<i128>)],
    hashes: &[i128],
    call: Call,
    holds: bool,
) -> Example {
    let rows = transactions
        .iter()
        .map(|(hash, status)| {
            vec![CellValue::Int(*hash), status.map_or(CellValue::Null, CellValue::Int)]
        })
        .collect();
    let columns = [("hash", SqlType::Int), ("status", SqlType::Int)];
    let transactions = ExampleTable::public("transactions", &columns, rows);
    let out_rows = hashes.iter().map(|hash| vec![CellValue::Int(*hash)]).collect();
    let out = ExampleTable::public("out", &[("hash", SqlType::Int)], out_rows);
    let query = select_where("transactions", "t", &["hash"], eq(column("status"), int(1)));
    Example {
        name,
        subject: out.name.clone(),
        tables: vec![transactions, out],
        query: Some(query),
        call,
        holds,
    }
}
