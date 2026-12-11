use std::collections::BTreeMap;

use sqlws_ir::{BinaryOp, Catalog, LawName, RelationalExpression, TableInstance, TableName};
use sqlws_laws::{
    Call, Example, Form, Relation, Site, World, as_axiom, bind, examples, forms, holds, names,
};

use super::duck::{duckdb_judges, probe_row_counts};
use super::examples::query_example;
use crate::fuzz::sample::sample_valid_datasets;
use crate::fuzz::sql_render::render_sql;
use crate::oracle::{DuckDbSession, OutputTypeHints};
use crate::support::dsl::{bin, int_lit, spec, ucol};
use crate::support::host::CatalogHost;

const SAMPLES_PER_SITE: usize = 500;
const SAMPLE_BOUND: usize = 3;
const SHARDS: usize = 24;

#[derive(Debug, Clone, Eq, PartialEq)]
struct SampledSite {
    catalog: Catalog,
    subject: TableName,
    query: Option<RelationalExpression>,
    call: Call,
}

impl SampledSite {
    fn subject(&self) -> Relation<'_> {
        let subject = match &self.query {
            Some(plan) => Relation::from_plan(&self.catalog, plan.clone()),
            None => Relation::from_table(&self.catalog, &self.subject),
        };
        subject.unwrap_or_else(|err| panic!("subject of {self:?} must resolve: {err:?}"))
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Verdicts {
    saw_true: bool,
    saw_false: bool,
}

impl Verdicts {
    fn record(&mut self, verdict: bool) {
        if verdict {
            self.saw_true = true;
        } else {
            self.saw_false = true;
        }
    }

    const fn merge(&mut self, other: Self) {
        self.saw_true |= other.saw_true;
        self.saw_false |= other.saw_false;
    }
}

struct SeededSite {
    form: Form,
    seed: u64,
    site: SampledSite,
}

fn site_form(law: &LawName) -> Form {
    let forms = forms(law).unwrap_or_else(|err| panic!("forms({law}) failed: {err:?}"));
    if forms.has(Form::Law) { Form::Law } else { Form::Axiom }
}

fn sites_of(law: &LawName, form: Form) -> Vec<SampledSite> {
    let examples = examples(law).unwrap_or_else(|err| panic!("examples({law}) failed: {err:?}"));
    let mut sites: Vec<SampledSite> = Vec::new();
    for site in examples.into_iter().filter_map(|example| site_of(law, form, example)) {
        if !sites.contains(&site) {
            sites.push(site);
        }
    }
    sites
}

fn site_of(law: &LawName, form: Form, example: Example) -> Option<SampledSite> {
    let call = match (form, &example.query) {
        (Form::Law, _) => example.call.clone(),
        (Form::Axiom, Some(_)) => return None,
        (Form::Axiom, None) => as_axiom(&example.call, &example.subject).unwrap_or_else(|err| {
            panic!("as_axiom failed for example `{}` of {law}: {err:?}", example.name)
        }),
    };
    Some(SampledSite {
        catalog: example.catalog(),
        subject: example.subject,
        query: example.query,
        call,
    })
}

fn sample_datasets(catalog: &Catalog, seed: u64) -> Vec<BTreeMap<TableName, TableInstance>> {
    let sample_spec = spec(catalog.clone(), Vec::new(), Vec::new(), SAMPLE_BOUND);
    sample_valid_datasets(&sample_spec, SAMPLE_BOUND, seed, SAMPLES_PER_SITE, |_| true)
}

fn subject_rows_of(
    session: &mut DuckDbSession,
    site: &SampledSite,
    subject: &Relation<'_>,
    datasets: &[BTreeMap<TableName, TableInstance>],
) -> Vec<TableInstance> {
    let Some(plan) = &site.query else {
        return datasets.iter().map(|dataset| table_of(dataset, &site.subject)).collect();
    };
    let sql = render_sql(plan);
    let hints = OutputTypeHints::from_schema(subject.columns());
    session
        .execute_batch_with_hints(&sql, &site.catalog, datasets, &hints)
        .unwrap_or_else(|err| panic!("DuckDB must run the query of {site:?}: {err:?}\n{sql}"))
}

fn table_of(dataset: &BTreeMap<TableName, TableInstance>, table: &TableName) -> TableInstance {
    dataset
        .get(table)
        .cloned()
        .unwrap_or_else(|| panic!("a dataset lacks the subject `{table}`: {dataset:#?}"))
}

fn check_site(session: &mut DuckDbSession, site: &SampledSite, form: Form, seed: u64) -> Verdicts {
    let catalog = &site.catalog;
    let host = CatalogHost { catalog };
    let subject = site.subject();
    let law_site = Site { subject: &subject, host: &host, form };
    let claims = bind(&site.call, &law_site)
        .unwrap_or_else(|err| panic!("bind failed for {site:?} in {form} form: {err:?}"));
    let [claim] = claims.as_slice() else {
        panic!("{site:?} must bind to one claim, got {claims:#?}");
    };
    let datasets = sample_datasets(catalog, seed);
    let counts = probe_row_counts(session, catalog, claim, &datasets);
    assert_eq!(counts.len(), datasets.len(), "one count row per dataset for {site:?}");
    let subject_rows = subject_rows_of(session, site, &subject, &datasets);
    assert_eq!(subject_rows.len(), datasets.len(), "one subject per dataset for {site:?}");
    let mut verdicts = Verdicts::default();
    let samples = datasets.iter().zip(&counts).zip(&subject_rows);
    for (index, ((dataset, probe_counts), subject_rows)) in samples.enumerate() {
        let duckdb_holds = probe_counts.iter().all(|count| *count == 0);
        let verdict = holds(&site.call, &law_site, &World::new(subject_rows, dataset));
        assert_eq!(
            verdict,
            Ok(duckdb_holds),
            "holds disagrees with DuckDB on dataset #{index} (seed {seed}):\ncall: {:?}\nform: {form}\nsubject: {}\nsubject rows: {subject_rows:?}\nprobe counts: {probe_counts:?}\ndataset: {dataset:#?}",
            site.call,
            site.subject,
        );
        verdicts.record(duckdb_holds);
    }
    verdicts
}

fn seeded_sites(law: &LawName) -> Vec<SeededSite> {
    let form = site_form(law);
    let sites = sites_of(law, form);
    assert!(!sites.is_empty(), "{law} has no example site");
    (0_u64..).zip(sites).map(|(seed, site)| SeededSite { form, seed, site }).collect()
}

fn check_shard(shard: usize) {
    let mut session = DuckDbSession::open().expect("DuckDB session must initialize");
    let sites: Vec<SeededSite> =
        names().iter().filter(|law| duckdb_judges(law)).flat_map(seeded_sites).collect();
    for seeded in sites.iter().skip(shard).step_by(SHARDS) {
        check_site(&mut session, &seeded.site, seeded.form, seeded.seed);
    }
}

fn holds_verdicts(seeded: &SeededSite) -> Verdicts {
    let site = &seeded.site;
    let host = CatalogHost { catalog: &site.catalog };
    let subject = site.subject();
    let law_site = Site { subject: &subject, host: &host, form: seeded.form };
    let mut verdicts = Verdicts::default();
    for dataset in sample_datasets(&site.catalog, seeded.seed) {
        let rows = table_of(&dataset, &site.subject);
        let verdict =
            holds(&site.call, &law_site, &World::new(&rows, &dataset)).unwrap_or_else(|err| {
                panic!("holds failed for {site:?}: {err:?}\ndataset: {dataset:#?}")
            });
        verdicts.record(verdict);
    }
    verdicts
}

#[test]
fn every_law_both_holds_and_fails_among_its_table_site_samples() {
    for law in names().into_iter().filter(duckdb_judges) {
        let mut verdicts = Verdicts::default();
        for seeded in seeded_sites(&law).iter().filter(|seeded| seeded.site.query.is_none()) {
            verdicts.merge(holds_verdicts(seeded));
        }
        assert!(
            verdicts.saw_true && verdicts.saw_false,
            "{law} must both hold and fail among the samples of its table sites: {verdicts:?}",
        );
    }
}

#[test]
fn holds_agrees_with_duckdb_shard_0() {
    check_shard(0);
}

#[test]
fn holds_agrees_with_duckdb_shard_1() {
    check_shard(1);
}

#[test]
fn holds_agrees_with_duckdb_shard_2() {
    check_shard(2);
}

#[test]
fn holds_agrees_with_duckdb_shard_3() {
    check_shard(3);
}

#[test]
fn holds_agrees_with_duckdb_shard_4() {
    check_shard(4);
}

#[test]
fn holds_agrees_with_duckdb_shard_5() {
    check_shard(5);
}

#[test]
fn holds_agrees_with_duckdb_shard_6() {
    check_shard(6);
}

#[test]
fn holds_agrees_with_duckdb_shard_7() {
    check_shard(7);
}

#[test]
fn holds_agrees_with_duckdb_shard_8() {
    check_shard(8);
}

#[test]
fn holds_agrees_with_duckdb_shard_9() {
    check_shard(9);
}

#[test]
fn holds_agrees_with_duckdb_shard_10() {
    check_shard(10);
}

#[test]
fn holds_agrees_with_duckdb_shard_11() {
    check_shard(11);
}

#[test]
fn holds_agrees_with_duckdb_shard_12() {
    check_shard(12);
}

#[test]
fn holds_agrees_with_duckdb_shard_13() {
    check_shard(13);
}

#[test]
fn holds_agrees_with_duckdb_shard_14() {
    check_shard(14);
}

#[test]
fn holds_agrees_with_duckdb_shard_15() {
    check_shard(15);
}

#[test]
fn holds_agrees_with_duckdb_shard_16() {
    check_shard(16);
}

#[test]
fn holds_agrees_with_duckdb_shard_17() {
    check_shard(17);
}

#[test]
fn holds_agrees_with_duckdb_shard_18() {
    check_shard(18);
}

#[test]
fn holds_agrees_with_duckdb_shard_19() {
    check_shard(19);
}

#[test]
fn holds_agrees_with_duckdb_shard_20() {
    check_shard(20);
}

#[test]
fn holds_agrees_with_duckdb_shard_21() {
    check_shard(21);
}

#[test]
fn holds_agrees_with_duckdb_shard_22() {
    check_shard(22);
}

#[test]
fn holds_agrees_with_duckdb_shard_23() {
    check_shard(23);
}

#[test]
fn a_query_site_reads_its_subject_rows_from_duckdb() {
    let b_is_one = bin(BinaryOp::Eq, ucol("b"), int_lit(1));
    let example = query_example(Vec::new(), b_is_one, Vec::new(), true);
    let law = example.call.law().clone();
    assert_eq!(site_of(&law, Form::Axiom, example.clone()), None);
    let site = site_of(&law, Form::Law, example).expect("a query example gives a law site");
    let mut session = DuckDbSession::open().expect("DuckDB session must initialize");
    let verdicts = check_site(&mut session, &site, Form::Law, 0);
    assert!(verdicts.saw_true && verdicts.saw_false, "{verdicts:?}");
}
