use std::collections::BTreeMap;
use std::fmt;

use proptest::prelude::BoxedStrategy;
use proptest::test_runner::{self, FileFailurePersistence, TestRunner};
use sqlws_ir::{
    Axiom, Catalog, Claim, ColumnDef, ColumnName, Law, RelationalExpression, SqlType, TableName,
    TableSchema, VerificationBound, VerificationSpec, validate_claim,
};
use z3::ast::Bool;
use z3::{Config, SatResult, Solver};

use crate::domain::InputDomain;
use crate::encode::alloc_input_tables;
use crate::error::SolverError;
use crate::fuzz::r#gen::{
    FuzzCase, join_aggregate_case_strategy, join_case_strategy, single_table_case_strategy,
};
use crate::legacy::old_encoders::{encode_axioms, encode_law_violation};
use crate::relational::encode_rel;
use crate::sym::{SymInputs, SymTable};
use crate::text_domain::TextDomain;
use crate::z3_ops::{try_and, z3_or};

use super::{axiom_claim, law_claim};

const MAX_AGREEMENT_BOUND: usize = 3;

type TableColumns<'a> = (&'a str, &'a [(&'a str, SqlType)]);

#[derive(Clone, Copy)]
enum Translated<'a> {
    Law(&'a Law),
    Axiom(&'a Axiom),
}

impl fmt::Display for Translated<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Law(law) => write!(f, "law {law}"),
            Self::Axiom(axiom) => write!(f, "axiom {axiom}"),
        }
    }
}

struct BoundEncoding<'a> {
    inputs: SymInputs,
    output: SymTable,
    schema_constraints: Vec<Bool>,
    text_domain: &'a TextDomain,
}

impl<'a> BoundEncoding<'a> {
    fn new(
        case: &FuzzCase,
        bound: usize,
        text_domain: &'a TextDomain,
    ) -> Result<Self, SolverError> {
        let (inputs, schema_constraints) =
            alloc_input_tables(&case.spec.catalog, bound, InputDomain::POSTGRES);
        let output = encode_rel(&case.plan, &inputs, text_domain)?;
        Ok(Self { inputs, output, schema_constraints, text_domain })
    }

    fn old_and_new(
        &self,
        translated: Translated<'_>,
        claim: &Claim,
    ) -> Result<(Bool, Bool), SolverError> {
        match translated {
            Translated::Law(law) => {
                let old = encode_law_violation(law, &self.inputs, &self.output)?;
                let new = z3_or(&self.probe_rows_present(claim)?);
                Ok((old, new))
            }
            Translated::Axiom(axiom) => {
                let old = encode_axioms(std::slice::from_ref(axiom), &self.inputs)?;
                let old = try_and(old.into_iter().map(Ok))?;
                let present = self.probe_rows_present(claim)?;
                let new = try_and(present.iter().map(|row_present| Ok(row_present.not())))?;
                Ok((old, new))
            }
        }
    }

    fn probe_rows_present(&self, claim: &Claim) -> Result<Vec<Bool>, SolverError> {
        let mut present = Vec::new();
        for probe in &claim.probes {
            let table = encode_rel(&probe.rows, &self.inputs, self.text_domain)?;
            present.extend(table.rows.into_iter().map(|row| row.present));
        }
        Ok(present)
    }

    fn disagreement(&self, old: &Bool, new: &Bool) -> SatResult {
        let solver = Solver::new();
        for constraint in &self.schema_constraints {
            solver.assert(constraint);
        }
        solver.assert(old.eq(new).not());
        solver.check()
    }
}

fn assert_agreement(plan: &RelationalExpression, spec: &VerificationSpec) {
    let case = FuzzCase { plan: plan.clone(), spec: spec.clone() };
    let laws = spec.laws.iter().map(|law| (Translated::Law(law), law_claim(plan, law)));
    let axioms = spec.axioms.iter().map(|axiom| (Translated::Axiom(axiom), axiom_claim(axiom)));
    let claims: Vec<(Translated<'_>, Claim)> = laws.chain(axioms).collect();
    for (translated, claim) in &claims {
        assert_eq!(
            validate_claim(&spec.catalog, claim),
            Ok(()),
            "{translated} translates to an invalid claim\n{}",
            case.fmt_context(),
        );
    }
    let probe_plans = claims.iter().flat_map(|(_, claim)| &claim.probes).map(|probe| &probe.rows);
    let text_domain = TextDomain::from_plans(std::iter::once(plan).chain(probe_plans));
    for bound in 1..=MAX_AGREEMENT_BOUND {
        z3::with_z3_config(&Config::new(), || {
            assert_agreement_at_bound(&case, &claims, bound, &text_domain);
        });
    }
}

fn assert_agreement_at_bound(
    case: &FuzzCase,
    claims: &[(Translated<'_>, Claim)],
    bound: usize,
    text_domain: &TextDomain,
) {
    let encoding = BoundEncoding::new(case, bound, text_domain).unwrap_or_else(|err| {
        panic!("bound {bound}: the query fails to encode: {err:?}\n{}", case.fmt_context())
    });
    for (translated, claim) in claims {
        let (old, new) = encoding.old_and_new(*translated, claim).unwrap_or_else(|err| {
            panic!("bound {bound}, {translated}: encoding fails: {err:?}\n{}", case.fmt_context())
        });
        assert_eq!(
            encoding.disagreement(&old, &new),
            SatResult::Unsat,
            "bound {bound}, {translated}: the old and new formulas disagree\n{}",
            case.fmt_context(),
        );
    }
}

fn agreement_config(default_cases: u32) -> test_runner::Config {
    let mut config = test_runner::Config {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource(
            "proptest-regressions",
        ))),
        ..test_runner::Config::with_source_file(file!())
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = default_cases;
    }
    config
}

fn run_agreement(default_cases: u32, strategy: &BoxedStrategy<FuzzCase>) {
    let mut runner = TestRunner::new(agreement_config(default_cases));
    runner
        .run(strategy, |case| {
            assert_agreement(&case.plan, &case.spec);
            Ok(())
        })
        .unwrap_or_else(|err| panic!("agreement suite failed:\n{err}"));
}

fn col(name: &str) -> ColumnName {
    ColumnName::new(name)
}

fn cols(names: &[&str]) -> Vec<ColumnName> {
    names.iter().copied().map(col).collect()
}

fn nullable_column((name, ty): &(&str, SqlType)) -> ColumnDef {
    ColumnDef { name: col(name), ty: *ty, nullable: true, numeric_typmod: None }
}

fn hand_built_case(
    tables: &[TableColumns<'_>],
    laws: Vec<Law>,
    axioms: Vec<Axiom>,
) -> (RelationalExpression, VerificationSpec) {
    let table_schema = |(name, columns): &TableColumns<'_>| {
        let columns = columns.iter().map(nullable_column).collect();
        (TableName::public(*name), TableSchema { columns })
    };
    let catalog = Catalog { tables: tables.iter().map(table_schema).collect::<BTreeMap<_, _>>() };
    let (first_table, _) = tables.first().expect("a hand-built case names a table");
    let plan = RelationalExpression::Scan { table: TableName::public(*first_table), alias: None };
    let max_bound = VerificationBound::new(MAX_AGREEMENT_BOUND).expect("the bound is positive");
    (plan, VerificationSpec { catalog, axioms, laws, max_bound })
}

fn int_keys_case() -> (RelationalExpression, VerificationSpec) {
    let t = TableName::public("t");
    let key_lists: [&[&str]; 4] = [&["a"], &["a", "b"], &[], &["dup_count"]];
    let mut laws: Vec<Law> = key_lists
        .iter()
        .flat_map(|columns| {
            [false, true]
                .map(|nulls_distinct| Law::Unique { columns: cols(columns), nulls_distinct })
        })
        .collect();
    laws.push(Law::NotNull { column: col("a") });
    laws.push(Law::PreservesSum {
        input_table: t.clone(),
        input_column: col("a"),
        output_column: col("b"),
    });
    let axioms = vec![
        Axiom::Unique { table: t.clone(), columns: cols(&["a"]), nulls_distinct: false },
        Axiom::Unique { table: t.clone(), columns: cols(&["a", "b"]), nulls_distinct: true },
        Axiom::NotNull { table: t.clone(), column: col("a") },
        Axiom::ForeignKey {
            child_table: t.clone(),
            child_column: col("a"),
            parent_table: t,
            parent_column: col("b"),
        },
    ];
    let int = SqlType::Int;
    hand_built_case(&[("t", &[("a", int), ("b", int), ("dup_count", int)])], laws, axioms)
}

fn mixed_totals_case() -> (RelationalExpression, VerificationSpec) {
    let n = TableName::public("n");
    let preserves_sum = |input: &str, output: &str| Law::PreservesSum {
        input_table: n.clone(),
        input_column: col(input),
        output_column: col(output),
    };
    let laws = vec![
        preserves_sum("x", "y"),
        preserves_sum("y", "x"),
        preserves_sum("x", "x"),
        Law::Unique { columns: cols(&["x"]), nulls_distinct: false },
    ];
    let axioms =
        vec![Axiom::Unique { table: n.clone(), columns: cols(&["x"]), nulls_distinct: true }];
    hand_built_case(&[("n", &[("x", SqlType::Numeric), ("y", SqlType::Int)])], laws, axioms)
}

fn text_reference_case() -> (RelationalExpression, VerificationSpec) {
    let laws = vec![Law::NotNull { column: col("parent_name") }];
    let axioms = vec![Axiom::ForeignKey {
        child_table: TableName::public("child"),
        child_column: col("parent_name"),
        parent_table: TableName::public("parent"),
        parent_column: col("name"),
    }];
    let tables: [TableColumns<'_>; 2] =
        [("child", &[("parent_name", SqlType::Text)]), ("parent", &[("name", SqlType::Text)])];
    hand_built_case(&tables, laws, axioms)
}

#[test]
fn single_table_cases_agree() {
    run_agreement(32, &single_table_case_strategy());
}

#[test]
fn join_cases_agree() {
    run_agreement(24, &join_case_strategy());
}

#[test]
fn join_aggregate_cases_agree() {
    run_agreement(20, &join_aggregate_case_strategy());
}

#[test]
fn hand_built_cases_agree() {
    for (plan, spec) in [int_keys_case(), mixed_totals_case(), text_reference_case()] {
        assert_agreement(&plan, &spec);
    }
}
