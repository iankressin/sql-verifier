use z3::ast::{Ast, Bool, Int, Real};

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

pub(crate) fn z3_sum_reals(terms: &[Real]) -> Real {
    fold_terms(terms, real_zero, Real::add)
}

pub(crate) fn real_zero() -> Real {
    Real::from_rational(0, 1)
}

pub(crate) fn pow10_int(exponent: u32) -> Int {
    let (mut power, mut square, mut remaining) = (Int::from_i64(1), Int::from_i64(10), exponent);
    while remaining > 0 {
        if remaining % 2 == 1 {
            power = (&power * &square).simplify();
        }
        remaining /= 2;
        if remaining > 0 {
            square = (&square * &square).simplify();
        }
    }
    power
}

pub(crate) fn try_and(terms: impl IntoIterator<Item = Result<Bool>>) -> Result<Bool> {
    Ok(z3_and(&terms.into_iter().collect::<Result<Vec<_>>>()?))
}

#[cfg(test)]
mod tests {
    use z3::ast::{Bool, Int, Real};
    use z3::{Config, SatResult, Solver, with_z3_config};

    use crate::error::SolverError;
    use crate::test_support::{eval_z3_bool, eval_z3_int};

    use super::{pow10_int, real_zero, try_and, z3_and, z3_or, z3_sum_ints, z3_sum_reals};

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
    fn try_and_joins_terms_and_returns_the_first_error() {
        with_z3_config(&Config::new(), || {
            assert!(eval_z3_bool(&try_and([]).expect("no terms")));
            assert!(eval_z3_bool(
                &try_and([Ok(Bool::from_bool(true)), Ok(Bool::from_bool(true))])
                    .expect("true and true")
            ));
            assert!(!eval_z3_bool(
                &try_and([Ok(Bool::from_bool(true)), Ok(Bool::from_bool(false))])
                    .expect("true and false")
            ));
            let failure = try_and([
                Ok(Bool::from_bool(true)),
                Err(SolverError::ModelMissing),
                Err(SolverError::invariant("later")),
            ])
            .expect_err("an error term fails the join");
            assert_eq!(failure, SolverError::ModelMissing);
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

    #[test]
    fn pow10_int_folds_to_a_single_numeral_for_every_exponent() {
        with_z3_config(&Config::new(), || {
            for exponent in [0_u32, 1, 2, 17, 18, 38] {
                let expected =
                    format!("1{}", "0".repeat(usize::try_from(exponent).expect("small")));
                assert_eq!(pow10_int(exponent).to_string(), expected);
            }
            let finest = pow10_int(16_383).to_string();
            assert_eq!(finest.len(), 16_384);
            assert!(finest.starts_with('1') && finest[1..].bytes().all(|byte| byte == b'0'));
        });
    }

    #[test]
    fn z3_sum_reals_handles_empty_and_multiple_terms() {
        with_z3_config(&Config::new(), || {
            let solver = Solver::new();
            solver.assert(z3_sum_reals(&[]).eq(real_zero()).not());
            assert_eq!(solver.check(), SatResult::Unsat);
            let halves =
                [Real::from_rational(1, 2), Real::from_rational(-3, 2), Real::from_rational(5, 4)];
            let solver = Solver::new();
            solver.assert(z3_sum_reals(&halves).eq(Real::from_rational(1, 4)).not());
            assert_eq!(solver.check(), SatResult::Unsat);
        });
    }
}
