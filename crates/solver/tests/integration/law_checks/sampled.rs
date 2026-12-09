use std::collections::BTreeMap;

use sqlws_ir::{Catalog, LawName, TableInstance, TableName};
use sqlws_laws::{
    Call, Form, Relation, Site, World, as_axiom, bind, examples, forms, holds, names,
};

use super::duck::probe_row_counts;
use crate::fuzz::sample::sample_valid_datasets;
use crate::oracle::DuckDbSession;
use crate::support::dsl::spec;
use crate::support::host::CatalogHost;

const SAMPLES_PER_SITE: usize = 500;
const SAMPLE_BOUND: usize = 3;
const SHARDS: usize = 4;

#[derive(Debug, Clone, Eq, PartialEq)]
struct SampledSite {
    catalog: Catalog,
    subject: TableName,
    call: Call,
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
}

fn site_form(law: &LawName) -> Form {
    let forms = forms(law).unwrap_or_else(|err| panic!("forms({law}) failed: {err:?}"));
    if forms.has(Form::Law) { Form::Law } else { Form::Axiom }
}

fn sites_of(law: &LawName, form: Form) -> Vec<SampledSite> {
    let examples = examples(law).unwrap_or_else(|err| panic!("examples({law}) failed: {err:?}"));
    let mut sites: Vec<SampledSite> = Vec::new();
    for example in examples {
        let call = match form {
            Form::Law => example.call.clone(),
            Form::Axiom => as_axiom(&example.call, &example.subject).unwrap_or_else(|err| {
                panic!("as_axiom failed for example `{}` of {law}: {err:?}", example.name)
            }),
        };
        let site = SampledSite { catalog: example.catalog(), subject: example.subject, call };
        if !sites.contains(&site) {
            sites.push(site);
        }
    }
    sites
}

fn sample_datasets(catalog: &Catalog, seed: u64) -> Vec<BTreeMap<TableName, TableInstance>> {
    let sample_spec = spec(catalog.clone(), Vec::new(), Vec::new(), SAMPLE_BOUND);
    sample_valid_datasets(&sample_spec, SAMPLE_BOUND, seed, SAMPLES_PER_SITE, |_| true)
}

fn check_site(session: &mut DuckDbSession, site: &SampledSite, form: Form, seed: u64) -> Verdicts {
    let catalog = &site.catalog;
    let host = CatalogHost { catalog };
    let subject = Relation::from_table(catalog, &site.subject)
        .unwrap_or_else(|err| panic!("subject of {site:?} must resolve: {err:?}"));
    let law_site = Site { subject: &subject, host: &host, form };
    let claims = bind(&site.call, &law_site)
        .unwrap_or_else(|err| panic!("bind failed for {site:?} in {form} form: {err:?}"));
    let [claim] = claims.as_slice() else {
        panic!("{site:?} must bind to one claim, got {claims:#?}");
    };
    let datasets = sample_datasets(catalog, seed);
    let counts = probe_row_counts(session, catalog, claim, &datasets);
    assert_eq!(counts.len(), datasets.len(), "one count row per dataset for {site:?}");
    let mut verdicts = Verdicts::default();
    for (index, (dataset, probe_counts)) in datasets.iter().zip(&counts).enumerate() {
        let duckdb_holds = probe_counts.iter().all(|count| *count == 0);
        let subject_rows = dataset.get(&site.subject).unwrap_or_else(|| {
            panic!("dataset #{index} lacks the subject `{}`: {dataset:#?}", site.subject)
        });
        let verdict = holds(&site.call, &law_site, &World::new(subject_rows, dataset));
        assert_eq!(
            verdict,
            Ok(duckdb_holds),
            "holds disagrees with DuckDB on dataset #{index} (seed {seed}):\ncall: {:?}\nform: {form}\nsubject: {}\nprobe counts: {probe_counts:?}\ndataset: {dataset:#?}",
            site.call,
            site.subject,
        );
        verdicts.record(duckdb_holds);
    }
    verdicts
}

fn check_law(session: &mut DuckDbSession, law: &LawName) {
    let form = site_form(law);
    let sites = sites_of(law, form);
    assert!(!sites.is_empty(), "{law} has no example site");
    let mut verdicts = Verdicts::default();
    for (seed, site) in (0_u64..).zip(&sites) {
        let site_verdicts = check_site(session, site, form, seed);
        verdicts.saw_true |= site_verdicts.saw_true;
        verdicts.saw_false |= site_verdicts.saw_false;
    }
    assert!(
        verdicts.saw_true && verdicts.saw_false,
        "{law} must both hold and fail among its samples: {verdicts:?}\nsites: {sites:#?}",
    );
}

fn check_shard(shard: usize) {
    let mut session = DuckDbSession::open().expect("DuckDB session must initialize");
    for (index, law) in names().iter().enumerate() {
        if index % SHARDS == shard {
            check_law(&mut session, law);
        }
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
