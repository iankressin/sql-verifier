use z3::ast::{Bool, Int};

use crate::error::Result;

fn fold_terms<T: Clone>(terms: &[T], empty: impl FnOnce() -> T, combine: fn(&[T]) -> T) -> T {
    match terms {
        [] => empty(),
        [only] => only.clone(),
        many => combine(many),
    }
}

fn z3_and(terms: &[Bool]) -> Bool {
    fold_terms(terms, || Bool::from_bool(true), Bool::and)
}

pub(crate) fn z3_or(terms: &[Bool]) -> Bool {
    fold_terms(terms, || Bool::from_bool(false), Bool::or)
}

pub(crate) fn z3_sum_ints(terms: &[Int]) -> Int {
    fold_terms(terms, || Int::from_i64(0), Int::add)
}

pub(crate) fn try_and(terms: impl IntoIterator<Item = Result<Bool>>) -> Result<Bool> {
    Ok(z3_and(&terms.into_iter().collect::<Result<Vec<_>>>()?))
}

pub(crate) fn try_or(terms: impl IntoIterator<Item = Result<Bool>>) -> Result<Bool> {
    Ok(z3_or(&terms.into_iter().collect::<Result<Vec<_>>>()?))
}

#[cfg(test)]
mod tests {
    use z3::ast::{Bool, Int};
    use z3::{Config, SatResult, Solver, with_z3_config};

    use crate::test_support::{eval_z3_bool, eval_z3_int};

    use super::{z3_and, z3_or, z3_sum_ints};

    #[test]
    fn z3_and_and_z3_or_handle_empty_singleton_and_multiple_terms() {
        with_z3_config(&Config::new(), || {
            let lhs = Bool::new_const("lhs");
            let mid = Bool::new_const("mid");
            let rhs = Bool::new_const("rhs");

            assert!(eval_z3_bool(&z3_and(&[])));
            assert_eq!(z3_and(std::slice::from_ref(&lhs)).to_string(), lhs.to_string());
            assert!(eval_z3_bool(&z3_and(&[Bool::from_bool(true), Bool::from_bool(true)])));
            assert!(!eval_z3_bool(&z3_and(&[
                Bool::from_bool(true),
                Bool::from_bool(false),
                Bool::from_bool(true),
            ])));

            assert!(!eval_z3_bool(&z3_or(&[])));
            assert_eq!(z3_or(std::slice::from_ref(&lhs)).to_string(), lhs.to_string());
            assert!(!eval_z3_bool(&z3_or(&[Bool::from_bool(false), Bool::from_bool(false)])));
            assert!(eval_z3_bool(&z3_or(&[
                Bool::from_bool(false),
                Bool::from_bool(true),
                Bool::from_bool(false),
            ])));

            let and_check = Solver::new();
            and_check.assert(
                z3_and(&[lhs.clone(), mid.clone(), rhs.clone()])
                    .eq(Bool::and(&[&lhs, &mid, &rhs]))
                    .not(),
            );
            assert_eq!(and_check.check(), SatResult::Unsat);

            let or_check = Solver::new();
            or_check.assert(
                z3_or(&[lhs.clone(), mid.clone(), rhs.clone()])
                    .eq(Bool::or(&[&lhs, &mid, &rhs]))
                    .not(),
            );
            assert_eq!(or_check.check(), SatResult::Unsat);
        });
    }

    #[test]
    fn z3_sum_ints_handles_empty_singleton_and_multiple_terms() {
        with_z3_config(&Config::new(), || {
            let first = Int::new_const("first");
            let second = Int::new_const("second");
            let third = Int::new_const("third");

            assert_eq!(eval_z3_int(&z3_sum_ints(&[])), 0);
            assert_eq!(z3_sum_ints(std::slice::from_ref(&first)).to_string(), first.to_string());
            assert_eq!(eval_z3_int(&z3_sum_ints(&[Int::from_i64(4), Int::from_i64(-9)])), -5);
            assert_eq!(
                eval_z3_int(&z3_sum_ints(&[Int::from_i64(1), Int::from_i64(2), Int::from_i64(7)])),
                10
            );
            let sum_check = Solver::new();
            sum_check.assert(
                z3_sum_ints(&[first.clone(), second.clone(), third.clone()])
                    .eq(Int::add(&[&first, &second, &third]))
                    .not(),
            );
            assert_eq!(sum_check.check(), SatResult::Unsat);
        });
    }
}
