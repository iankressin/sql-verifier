use std::cmp::Ordering;

use sqlws_ir::{
    AggOp, ColumnName, IrError, JoinKind, Message, Piece, Probe, RelationName, ScalarExpression,
    SqlType, TableInstance, TableName, TypeContext,
};

use crate::host::{HostError, TableRef};
use crate::law::LawError;
use crate::relation::Relation;
use crate::shared::logic::{TwoValued, all, always, any, int, is_not_null, is_null, is_true, neq};
use crate::shared::world::{Total, World, WorldError, sum};
use crate::site::Site;

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Measure {
    Sum(ColumnName),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Compare {
    Equal,
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Totals {
    input: TableRef,
    input_table: TableName,
    input_measure: Measure,
    output_measure: Measure,
    compare: Compare,
}

impl Totals {
    pub(crate) fn bind(
        site: &Site<'_>,
        input: &TableRef,
        input_measure: Measure,
        output_measure: Measure,
        compare: Compare,
    ) -> Result<Self, LawError> {
        let rows = site.host.relation(input)?;
        let input_table = resolved_table(&rows, input)?;
        require_summable(&rows, &input_measure, TypeContext::PreservesSumInputColumn)?;
        require_summable(site.subject, &output_measure, TypeContext::PreservesSumOutputColumn)?;
        Ok(Self { input: input.clone(), input_table, input_measure, output_measure, compare })
    }

    pub(crate) fn probes(&self, site: &Site<'_>) -> Result<Vec<Probe>, LawError> {
        let total = ColumnName::new("total");
        let (input_name, output_name) = (ColumnName::new("input"), ColumnName::new("output"));
        let (input_alias, output_alias) = (RelationName::new("input"), RelationName::new("output"));
        let host_relation = site.host.relation(&self.input)?;
        let input_op = aggregate(&host_relation, &self.input_measure)?;
        let output_op = aggregate(site.subject, &self.output_measure)?;
        // An ungrouped aggregate returns one row even over no rows, so the join ON TRUE yields
        // one row.
        let input =
            host_relation.group(&[], vec![(input_op, total.clone())])?.rename(&input_alias)?;
        let output = site
            .subject
            .clone()
            .group(&[], vec![(output_op, total.clone())])?
            .rename(&output_alias)?;
        let (i, o) = (input.col(&total)?, output.col(&total)?);
        let rows = input
            .join(JoinKind::Inner, output, always())?
            .filter(breaks(self.compare, i.clone(), o.clone()))?
            .project(vec![(i, input_name.clone()), (o, output_name.clone())])?;
        let says = self.sentence(input_name, output_name);
        Ok(vec![Probe { rows: rows.into_plan(), says }])
    }

    pub(crate) fn holds(&self, world: &World<'_>) -> Result<bool, WorldError> {
        let input = measured(world.table(&self.input_table)?, &self.input_measure)?;
        let output = measured(world.subject(), &self.output_measure)?;
        Ok(input.compare(output)? == Ordering::Equal)
    }

    fn sentence(&self, input: ColumnName, output: ColumnName) -> Message {
        let output_text = measure_text(&self.output_measure, None);
        let input_text = measure_text(&self.input_measure, Some(&self.input_table));
        Message(vec![
            Piece::Text(format!("{output_text} = ")),
            Piece::Count(output),
            Piece::Text(format!(", {input_text} = ")),
            Piece::Count(input),
        ])
    }
}

fn resolved_table(rows: &Relation<'_>, input: &TableRef) -> Result<TableName, HostError> {
    rows.table().cloned().ok_or_else(|| HostError::UnknownTable(input.clone()))
}

fn require_summable(
    rows: &Relation<'_>,
    measure: &Measure,
    context: TypeContext,
) -> Result<(), IrError> {
    let actual = match measure {
        Measure::Sum(column) => rows.column_type(column)?,
    };
    if summable(actual) {
        return Ok(());
    }
    Err(IrError::TypeMismatch { expected: SqlType::Int, actual, context })
}

pub(crate) const fn summable(ty: SqlType) -> bool {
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

fn aggregate(rows: &Relation<'_>, measure: &Measure) -> Result<AggOp, IrError> {
    match measure {
        Measure::Sum(column) => Ok(AggOp::Sum(rows.col_ref(column)?)),
    }
}

fn measured(rows: &TableInstance, measure: &Measure) -> Result<Total, WorldError> {
    match measure {
        Measure::Sum(column) => sum(rows, column),
    }
}

fn measure_text(measure: &Measure, table: Option<&TableName>) -> String {
    match (measure, table) {
        (Measure::Sum(column), None) => format!("SUM({column})"),
        (Measure::Sum(column), Some(table)) => format!("SUM({table}.{column})"),
    }
}

// SQL SUM over zero non-NULL rows returns NULL, and the law reads a NULL total as 0.
fn breaks(compare: Compare, i: ScalarExpression, o: ScalarExpression) -> TwoValued {
    match compare {
        Compare::Equal => any([
            all([is_null(i.clone()), is_true(neq(o.clone(), int(0)))]),
            all([is_null(o.clone()), is_true(neq(i.clone(), int(0)))]),
            all([is_not_null(i.clone()), is_not_null(o.clone()), is_true(neq(i, o))]),
        ]),
    }
}
