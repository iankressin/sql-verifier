use sqlws_ir::{
    CellValue, ColumnName, IrError, LawName, Numeric, Probe, SqlType, TableName, TypeContext,
};

use crate::call::{Args, Call, Value};
use crate::example::{Example, ExampleTable};
use crate::host::TableRef;
use crate::law::{Law, LawDoc, LawError};
use crate::params::{Param, Params, SubjectFields};
use crate::shared::options::by::By;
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
        meaning: "`COALESCE(SUM(input_table.input_column), 0) = COALESCE(SUM(output_column), 0)` where the input side sums the raw base table. Unqualified `input_table.input_column` resolves through `[session].search_path`; `input_schema.input_table.input_column` binds directly (double-quoted identifiers supported; 4-part catalog-qualified names exit `2`). Each column must be `int` or `numeric`, in any combination; an `int` total is compared as `numeric` against a `numeric` one.",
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
        options: &[],
        subject: SubjectFields::OUTPUT,
    };

    fn bind(args: &mut Args<'_>, site: &Site<'_>) -> Result<Self, LawError> {
        let input = args.table("input_table", "input_schema")?;
        let input_column = args.column("input_column")?;
        let output_column = args.column("output_column")?;
        let rows = site.host.relation(&input)?;
        let input_measure =
            Measure::sum(&rows, input_column, not_summable(TypeContext::PreservesSumInputColumn))?;
        let output_measure = Measure::sum(
            site.subject,
            output_column,
            not_summable(TypeContext::PreservesSumOutputColumn),
        )?;
        let input = InputSide { table: input, filter: Filtered::default(), measure: input_measure };
        let totals = Totals::bind(site, input, output_measure, By::default(), Compare::Equal)?;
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
        site.subject
            .columns()
            .columns
            .iter()
            .filter(|output| summable(output.ty))
            .flat_map(|output| {
                inputs.iter().map(|(table, input)| candidate(table, input, &output.name))
            })
            .collect()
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

fn call() -> Call {
    Call::new(LawName::new(PreservesSum::DOC.name))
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
