//! Link check: proves the prebuilt Z3 library downloads, links, solves, and tears down cleanly.

use z3::ast::Int;
use z3::{SatResult, Solver};

#[test]
fn z3_finds_the_only_integer_strictly_between_zero_and_two() {
    let x = Int::new_const("x");
    let solver = Solver::new();
    solver.assert(x.gt(0));
    solver.assert(x.lt(2));

    assert_eq!(solver.check(), SatResult::Sat);
    let model = solver.get_model().expect("a satisfiable check yields a model");
    assert_eq!(model.eval(&x, true).and_then(|value| value.as_i64()), Some(1));
}
