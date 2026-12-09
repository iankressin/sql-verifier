use std::collections::BTreeMap;

use sqlws_ir::{Axiom, Claim, ColumnName, Law, LawName, TableInstance, TableName};
use sqlws_laws::{Call, Form, LawError, Relation, Site, Value, World, as_axiom, bind, holds};

use super::host::CatalogHost;
use crate::fuzz::r#gen::FuzzCase;

pub(crate) fn call_for_law(law: &Law) -> Call {
    match law {
        Law::Unique { columns, nulls_distinct } => unique_call(columns, *nulls_distinct),
        Law::NotNull { column } => not_null_call(column),
        Law::PreservesSum { input_table, input_column, output_column } => {
            Call::new(LawName::new("preserves_sum"))
                .with("input_table", Value::Table(input_table.name().clone()))
                .with("input_schema", Value::Schema(input_table.schema().clone()))
                .with("input_column", Value::Column(input_column.clone()))
                .with("output_column", Value::Column(output_column.clone()))
        }
    }
}

pub(crate) fn call_for_axiom(axiom: &Axiom) -> (TableName, Call) {
    match axiom {
        Axiom::Unique { table, columns, nulls_distinct } => {
            (table.clone(), unique_call(columns, *nulls_distinct))
        }
        Axiom::NotNull { table, column } => (table.clone(), not_null_call(column)),
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
            let call = Call::new(LawName::new("foreign_key"))
                .with("child_column", Value::Column(child_column.clone()))
                .with("parent_table", Value::Table(parent_table.name().clone()))
                .with("parent_schema", Value::Schema(parent_table.schema().clone()))
                .with("parent_column", Value::Column(parent_column.clone()));
            (child_table.clone(), call)
        }
    }
}

fn unique_call(columns: &[ColumnName], nulls_distinct: bool) -> Call {
    Call::new(LawName::new("unique"))
        .with("columns", Value::Columns(columns.to_vec()))
        .with("nulls_distinct", Value::Flag(nulls_distinct))
}

fn not_null_call(column: &ColumnName) -> Call {
    Call::new(LawName::new("not_null")).with("column", Value::Column(column.clone()))
}

#[derive(Debug, Clone)]
pub(crate) struct CaseClaims {
    pub(crate) laws: Vec<Claim>,
    pub(crate) axioms: Vec<Claim>,
}

pub(crate) fn claims_for_case(case: &FuzzCase) -> CaseClaims {
    let host = CatalogHost { catalog: &case.spec.catalog };
    let query = Relation::from_plan(&case.spec.catalog, case.plan.clone()).unwrap_or_else(|err| {
        panic!("the fuzz plan must lower to a relation: {err:?}\n{}", case.fmt_context())
    });
    let law_site = Site { subject: &query, host: &host, form: Form::Law };
    let laws = case
        .spec
        .laws
        .iter()
        .flat_map(|law| bind_or_panic(case, &call_for_law(law), &law_site))
        .collect();
    let axioms = case.spec.axioms.iter().flat_map(|axiom| axiom_claims(case, axiom)).collect();
    CaseClaims { laws, axioms }
}

fn axiom_claims(case: &FuzzCase, axiom: &Axiom) -> Vec<Claim> {
    let host = CatalogHost { catalog: &case.spec.catalog };
    let (table, call) = call_for_axiom(axiom);
    let subject = Relation::from_table(&case.spec.catalog, &table).unwrap_or_else(|err| {
        panic!("axiom table `{table}` must be in the catalog: {err:?}\n{}", case.fmt_context())
    });
    let call = as_axiom(&call, &table).unwrap_or_else(|err| {
        panic!("as_axiom failed for {axiom:?}: {err:?}\n{}", case.fmt_context())
    });
    bind_or_panic(case, &call, &Site { subject: &subject, host: &host, form: Form::Axiom })
}

fn bind_or_panic(case: &FuzzCase, call: &Call, site: &Site<'_>) -> Vec<Claim> {
    bind(call, site).unwrap_or_else(|err| {
        panic!("bind failed for {call:?} in {} form: {err:?}\n{}", site.form, case.fmt_context())
    })
}

pub(crate) fn holds_for_law(
    case: &FuzzCase,
    law: &Law,
    inputs: &BTreeMap<TableName, TableInstance>,
    output: &TableInstance,
) -> Result<bool, LawError> {
    let host = CatalogHost { catalog: &case.spec.catalog };
    let query = Relation::from_plan(&case.spec.catalog, case.plan.clone())?;
    let site = Site { subject: &query, host: &host, form: Form::Law };
    holds(&call_for_law(law), &site, &World::new(output, inputs))
}
