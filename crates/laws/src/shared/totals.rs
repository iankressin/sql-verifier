use std::cmp::Ordering;

use sqlws_ir::{
    AggOp, ColumnName, IrError, JoinKind, Message, Piece, Probe, RelationName, ScalarExpression,
    SqlType, TableInstance, TableName,
};

use crate::host::{HostError, TableRef};
use crate::law::LawError;
use crate::relation::Relation;
use crate::shared::logic::{TwoValued, all, always, any, int, is_not_null, is_null, is_true, neq};
use crate::shared::options::filtered::Filtered;
use crate::shared::world::{Total, World, WorldError, count, sum};
use crate::site::Site;

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Measure {
    Sum(ColumnName),
    Rows,
}

impl Measure {
    pub(crate) fn sum(
        rows: &Relation<'_>,
        column: ColumnName,
        not_summable: impl FnOnce(SqlType) -> LawError,
    ) -> Result<Self, LawError> {
        let actual = rows.column_type(&column)?;
        if summable(actual) {
            return Ok(Self::Sum(column));
        }
        Err(not_summable(actual))
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Compare {
    Equal,
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct InputSide {
    pub(crate) table: TableRef,
    pub(crate) filter: Filtered,
    pub(crate) measure: Measure,
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Totals {
    input: InputSide,
    input_table: TableName,
    output_measure: Measure,
    compare: Compare,
}

impl Totals {
    pub(crate) fn bind(
        site: &Site<'_>,
        input: InputSide,
        output: Measure,
        compare: Compare,
    ) -> Result<Self, LawError> {
        let rows = site.host.relation(&input.table)?;
        let input_table = resolved_table(&rows, &input.table)?;
        Ok(Self { input, input_table, output_measure: output, compare })
    }

    pub(crate) fn probes(&self, site: &Site<'_>) -> Result<Vec<Probe>, LawError> {
        let total = ColumnName::new("total");
        let (input_name, output_name) = (ColumnName::new("input"), ColumnName::new("output"));
        let (input_alias, output_alias) = (RelationName::new("input"), RelationName::new("output"));
        let host_relation = self.input.filter.apply(site.host.relation(&self.input.table)?)?;
        let input_op = aggregate(&host_relation, &self.input.measure)?;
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
        let input_rows = self.input.filter.keep(world.table(&self.input_table)?)?;
        let input = measured(&input_rows, &self.input.measure)?;
        let output = measured(world.subject(), &self.output_measure)?;
        Ok(input.compare(output)? == Ordering::Equal)
    }

    fn sentence(&self, input: ColumnName, output: ColumnName) -> Message {
        let output_text = measure_text(&self.output_measure, None);
        let mut input_text = measure_text(&self.input.measure, Some(&self.input_table));
        if self.input.filter.keeps_any() {
            input_text.push_str(" (filtered)");
        }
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
        Measure::Rows => Ok(AggOp::CountStar),
    }
}

fn measured(rows: &TableInstance, measure: &Measure) -> Result<Total, WorldError> {
    match measure {
        Measure::Sum(column) => sum(rows, column),
        Measure::Rows => count(rows),
    }
}

fn measure_text(measure: &Measure, table: Option<&TableName>) -> String {
    match (measure, table) {
        (Measure::Sum(column), None) => format!("SUM({column})"),
        (Measure::Sum(column), Some(table)) => format!("SUM({table}.{column})"),
        (Measure::Rows, None) => "COUNT(*)".to_owned(),
        (Measure::Rows, Some(table)) => format!("COUNT(*) FROM {table}"),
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sqlws_ir::{
        BinaryOp, Catalog, CellValue, ColumnName, ColumnRef, LawName, Literal, Message, Piece,
        Probe, ProjectionItem, RelationName, RelationalExpression, Row, ScalarExpression, SqlType,
        TableInstance, TableName, validate_plan,
    };

    use super::{Compare, InputSide, Measure, Totals};
    use crate::host::{Host, TableRef};
    use crate::params::Form;
    use crate::relation::Relation;
    use crate::shared::options::filtered::Filtered;
    use crate::shared::world::World;
    use crate::site::Site;
    use crate::testing::{PublicHost, public_catalog};

    fn catalog() -> Catalog {
        public_catalog(&[("t", &[("a", SqlType::Int)]), ("u", &[("a", SqlType::Int)])])
    }

    fn t() -> TableRef {
        TableRef { schema: None, name: RelationName::new("t") }
    }

    fn rows(values: &[Option<i128>]) -> TableInstance {
        let rows = values
            .iter()
            .map(|value| Row { cells: vec![value.map_or(CellValue::Null, CellValue::Int)] })
            .collect();
        TableInstance { columns: vec![ColumnName::new("a")], rows }
    }

    fn holds(totals: &Totals, input: &[Option<i128>], output: &[Option<i128>]) -> bool {
        let tables = BTreeMap::from([(TableName::public("t"), rows(input))]);
        let subject = rows(output);
        totals.holds(&World::new(&subject, &tables)).unwrap()
    }

    fn only_probe(totals: &Totals, site: &Site<'_>, catalog: &Catalog) -> Probe {
        let mut probes = totals.probes(site).unwrap();
        assert_eq!(probes.len(), 1);
        let probe = probes.remove(0);
        assert!(validate_plan(catalog, &probe.rows).is_ok(), "{probe:?}");
        probe
    }

    fn counts(input_text: &str) -> Message {
        Message(vec![
            Piece::Text("COUNT(*) = ".to_owned()),
            Piece::Count(ColumnName::new("output")),
            Piece::Text(input_text.to_owned()),
            Piece::Count(ColumnName::new("input")),
        ])
    }

    fn rows_against_rows(site: &Site<'_>, filter: Filtered) -> Totals {
        let input = InputSide { table: t(), filter, measure: Measure::Rows };
        Totals::bind(site, input, Measure::Rows, Compare::Equal).unwrap()
    }

    #[test]
    fn rows_measure_counts_and_says_count() {
        let catalog = catalog();
        let host = PublicHost { catalog: &catalog };
        let subject = Relation::from_table(&catalog, &TableName::public("u")).unwrap();
        let site = Site { subject: &subject, host: &host, form: Form::Law };

        let totals = rows_against_rows(&site, Filtered::default());
        let probe = only_probe(&totals, &site, &catalog);

        assert_eq!(probe.says, counts(", COUNT(*) FROM public.t = "));
        assert!(holds(&totals, &[Some(1), Some(1)], &[None, Some(7)]));
        assert!(!holds(&totals, &[Some(1), Some(1)], &[Some(1)]));
        assert!(holds(&totals, &[], &[]));
        assert!(!holds(&totals, &[], &[None]));
    }

    #[test]
    fn filtered_input_says_filtered() {
        let catalog = catalog();
        let host = PublicHost { catalog: &catalog };
        let a = ScalarExpression::Column(ColumnRef::unqualified(ColumnName::new("a")));
        let positive = ScalarExpression::Binary {
            op: BinaryOp::Gt,
            left: Box::new(a.clone()),
            right: Box::new(ScalarExpression::Literal(Literal::Int(0))),
        };
        let scan = RelationalExpression::Scan { table: TableName::public("t"), alias: None };
        let query = RelationalExpression::Project {
            input: Box::new(RelationalExpression::Filter {
                input: Box::new(scan),
                predicate: positive,
            }),
            items: vec![ProjectionItem { expr: a, alias: ColumnName::new("a") }],
        };
        let subject = Relation::from_plan(&catalog, query).unwrap();
        let site = Site { subject: &subject, host: &host, form: Form::Law };
        let input = host.relation(&t()).unwrap();
        let filter = Filtered::bind(&LawName::new("preserves_count"), &site, &input, true).unwrap();
        assert!(filter.keeps_any());

        let totals = rows_against_rows(&site, filter);
        let probe = only_probe(&totals, &site, &catalog);

        assert_eq!(probe.says, counts(", COUNT(*) FROM public.t (filtered) = "));
        assert!(holds(&totals, &[Some(1), None, Some(0), Some(1)], &[Some(1), Some(1)]));
        assert!(!holds(&totals, &[Some(1), None, Some(0)], &[Some(1), Some(0)]));
    }
}
