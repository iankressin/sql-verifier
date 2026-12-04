mod expr;
mod plan;
mod schema;

use std::collections::BTreeSet;
use std::fmt::Debug;

use proptest::prelude::{BoxedStrategy, Just, Strategy};
use proptest::strategy::Union;
use sqlws_ir::{
    RelationalExpression, VerificationBound, VerificationSpec, validate_plan, validate_spec,
};

use plan::{join_plan_strategy, single_table_plan_strategy};
use schema::{axioms_strategy, join_setup_strategy, laws_strategy, single_table_catalog_strategy};

#[derive(Clone, Debug)]
pub(crate) struct FuzzCase {
    pub(crate) plan: RelationalExpression,
    pub(crate) spec: VerificationSpec,
}

impl FuzzCase {
    pub(crate) fn fmt_context(&self) -> String {
        format!("plan: {:#?}\nspec: {:#?}", self.plan, self.spec)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum JoinShape {
    Plain,
    Aggregated,
}

const fn bound(value: usize) -> VerificationBound {
    match VerificationBound::new(value) {
        Some(bound) => bound,
        None => VerificationBound::MIN,
    }
}

#[must_use = "proptest strategies do nothing unless executed"]
pub(crate) fn single_table_case_strategy() -> BoxedStrategy<FuzzCase> {
    (single_table_catalog_strategy(), (2_usize..=3_usize).prop_map(bound))
        .prop_flat_map(|(catalog, max_bound)| {
            let plan_strategy = single_table_plan_strategy(&catalog);
            let axioms_strategy = axioms_strategy(&catalog);
            (Just(catalog), Just(max_bound), plan_strategy, axioms_strategy)
        })
        .prop_flat_map(|(catalog, max_bound, built, axioms)| {
            let laws = laws_strategy(&catalog, &built.schema);
            (Just(catalog), Just(max_bound), Just(built.plan), Just(axioms), laws)
        })
        .prop_map(|(catalog, max_bound, plan, axioms, laws)| {
            finalize_case(plan, VerificationSpec { catalog, axioms, laws, max_bound })
        })
        .boxed()
}

#[must_use = "proptest strategies do nothing unless executed"]
pub(crate) fn join_case_strategy() -> BoxedStrategy<FuzzCase> {
    build_join_case_strategy(JoinShape::Plain)
}

#[must_use = "proptest strategies do nothing unless executed"]
pub(crate) fn join_aggregate_case_strategy() -> BoxedStrategy<FuzzCase> {
    build_join_case_strategy(JoinShape::Aggregated)
}

fn build_join_case_strategy(shape: JoinShape) -> BoxedStrategy<FuzzCase> {
    join_setup_strategy()
        .prop_flat_map(move |setup| {
            let plan_strategy = join_plan_strategy(&setup, shape);
            let axioms_strategy = axioms_strategy(&setup.catalog);
            (Just(setup.catalog), plan_strategy, axioms_strategy)
        })
        .prop_flat_map(|(catalog, built, axioms)| {
            let laws = laws_strategy(&catalog, &built.schema);
            (Just(catalog), Just(built.plan), Just(axioms), laws)
        })
        .prop_map(|(catalog, plan, axioms, laws)| {
            finalize_case(plan, VerificationSpec { catalog, axioms, laws, max_bound: bound(2) })
        })
        .boxed()
}

fn finalize_case(plan: RelationalExpression, spec: VerificationSpec) -> FuzzCase {
    let schema = validate_plan(&spec.catalog, &plan)
        .unwrap_or_else(|err| panic!("generated plan failed validate_plan: {err:?}"));
    validate_spec(&spec, &schema)
        .unwrap_or_else(|err| panic!("generated spec failed validate_spec: {err:?}"));
    FuzzCase { plan, spec }
}

pub(super) fn weighted_union<T: Debug + 'static>(
    arms: Vec<(u32, BoxedStrategy<T>)>,
) -> BoxedStrategy<T> {
    Union::new_weighted(arms).boxed()
}

pub(super) fn single_and_pair_subsets<T: Clone>(
    items: &[T],
    pair_allowed: impl Fn(&T, &T) -> bool,
) -> (Vec<Vec<T>>, Vec<Vec<T>>) {
    let mut singles = Vec::with_capacity(items.len());
    let mut pairs = Vec::new();
    for (i, first) in items.iter().enumerate() {
        singles.push(vec![first.clone()]);
        for second in items.iter().skip(i + 1) {
            if pair_allowed(first, second) {
                pairs.push(vec![first.clone(), second.clone()]);
            }
        }
    }
    (singles, pairs)
}

pub(super) fn dedup_ordered<T: Clone + Ord>(items: Vec<T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}
