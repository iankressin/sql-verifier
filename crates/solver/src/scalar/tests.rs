use sqlws_ir::{
    BinaryOp, ColumnName, ColumnRef, Literal, RelationalExpression, ScalarExpression, SqlType,
    TableName, UnaryOp,
};
use z3::ast::{Bool, Int};
use z3::{Config, SatResult, Solver, with_z3_config};

use crate::sym::{SymBool, SymColMeta, SymInt, SymVal};
use crate::test_support::{
    assert_invariant_err, col_meta, eval_z3_bool, eval_z3_int, mk_bool, mk_int,
};
use crate::text_domain::TextDomain;

use super::{eval_predicate, eval_scalar};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TriBool {
    True,
    False,
    Unknown,
}

fn empty_domain() -> TextDomain {
    let plan = RelationalExpression::Scan { table: TableName::new("t"), alias: None };
    TextDomain::from_plan(&plan)
}

fn text_domain_with(literals: &[&str]) -> TextDomain {
    let mut predicate = lit_bool(true);
    for &text in literals {
        let eq = bin(BinaryOp::Eq, col_expr(None, "s"), lit_text(text));
        predicate = bin(BinaryOp::And, predicate, eq);
    }
    let plan = RelationalExpression::Filter {
        input: Box::new(RelationalExpression::Scan { table: TableName::new("t"), alias: None }),
        predicate,
    };
    TextDomain::from_plan(&plan)
}

fn lit_null() -> ScalarExpression {
    ScalarExpression::Literal(Literal::Null)
}

fn lit_int(value: i64) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Int(value))
}

fn lit_bool(value: bool) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Bool(value))
}

fn lit_text(value: &str) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Text(value.to_owned()))
}

fn col_expr(qualifier: Option<&str>, name: &str) -> ScalarExpression {
    let col_ref = qualifier.map_or_else(
        || ColumnRef::unqualified(ColumnName::new(name)),
        |table| ColumnRef::qualified(TableName::new(table), ColumnName::new(name)),
    );
    ScalarExpression::Column(col_ref)
}

fn un(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Unary { op, expr: Box::new(expr) }
}

fn bin(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
}

fn tri_from_bool(value: bool) -> TriBool {
    if value { TriBool::True } else { TriBool::False }
}

fn assert_sym_bool(actual: &SymBool, expected: TriBool) {
    assert_eq!(eval_z3_bool(&actual.is_null), expected == TriBool::Unknown);
    assert_eq!(eval_z3_bool(&actual.is_true()), expected == TriBool::True);
    assert_eq!(eval_z3_bool(&actual.is_false()), expected == TriBool::False);
    if expected != TriBool::Unknown {
        assert_eq!(eval_z3_bool(&actual.val), expected == TriBool::True);
    }
}

fn assert_scalar_bool(
    expr: &ScalarExpression,
    schema: &[SymColMeta],
    vals: &[SymVal],
    domain: &TextDomain,
    expected: TriBool,
) {
    let val = eval_scalar(expr, schema, vals, domain).expect("expected Ok(Some(SymVal::Bool))");
    match val {
        Some(SymVal::Bool(sym)) => assert_sym_bool(&sym, expected),
        other => panic!("expected Some(SymVal::Bool), got {other:?}"),
    }
}

fn assert_scalar_int(
    expr: &ScalarExpression,
    schema: &[SymColMeta],
    vals: &[SymVal],
    domain: &TextDomain,
    expected: Option<i64>,
) {
    let val = eval_scalar(expr, schema, vals, domain).expect("expected Ok(Some(SymVal::Int))");
    match val {
        Some(SymVal::Int(sym)) => {
            assert_eq!(eval_z3_bool(&sym.is_null), expected.is_none());
            if let Some(expected_val) = expected {
                assert_eq!(eval_z3_int(&sym.val), expected_val);
            }
        }
        other => panic!("expected Some(SymVal::Int), got {other:?}"),
    }
}

fn assert_scalar_text(
    expr: &ScalarExpression,
    schema: &[SymColMeta],
    vals: &[SymVal],
    domain: &TextDomain,
    expected: Option<i64>,
) {
    let val = eval_scalar(expr, schema, vals, domain).expect("expected Ok(Some(SymVal::Text))");
    match val {
        Some(SymVal::Text(sym)) => {
            assert_eq!(eval_z3_bool(&sym.is_null), expected.is_none());
            if let Some(expected_id) = expected {
                assert_eq!(eval_z3_int(&sym.val), expected_id);
            }
        }
        other => panic!("expected Some(SymVal::Text), got {other:?}"),
    }
}

fn assert_predicate_eq(
    expr: &ScalarExpression,
    schema: &[SymColMeta],
    vals: &[SymVal],
    domain: &TextDomain,
    expected: bool,
) {
    let pred = eval_predicate(expr, schema, vals, domain).expect("expected Ok predicate");
    assert_eq!(eval_z3_bool(&pred), expected);
}

#[test]
fn kleene_scalar_and_or_not_with_null_literals() {
    with_z3_config(&Config::new(), || {
        let domain = empty_domain();
        let schema = vec![
            col_meta(None, "unk_false", SqlType::Bool),
            col_meta(None, "unk_true", SqlType::Bool),
        ];
        let vals = vec![SymVal::Bool(mk_bool(true, false)), SymVal::Bool(mk_bool(true, true))];

        let cases = [
            (bin(BinaryOp::And, lit_bool(true), lit_null()), TriBool::Unknown),
            (bin(BinaryOp::And, lit_null(), lit_bool(true)), TriBool::Unknown),
            (bin(BinaryOp::And, lit_bool(false), lit_null()), TriBool::False),
            (bin(BinaryOp::And, lit_null(), lit_bool(false)), TriBool::False),
            (bin(BinaryOp::And, lit_null(), lit_null()), TriBool::Unknown),
            (bin(BinaryOp::Or, lit_bool(true), lit_null()), TriBool::True),
            (bin(BinaryOp::Or, lit_null(), lit_bool(true)), TriBool::True),
            (bin(BinaryOp::Or, lit_bool(false), lit_null()), TriBool::Unknown),
            (bin(BinaryOp::Or, lit_null(), lit_bool(false)), TriBool::Unknown),
            (bin(BinaryOp::Or, lit_null(), lit_null()), TriBool::Unknown),
            (un(UnaryOp::Not, lit_bool(true)), TriBool::False),
            (un(UnaryOp::Not, lit_bool(false)), TriBool::True),
            (un(UnaryOp::Not, lit_null()), TriBool::Unknown),
            (un(UnaryOp::Not, col_expr(None, "unk_false")), TriBool::Unknown),
            (un(UnaryOp::Not, col_expr(None, "unk_true")), TriBool::Unknown),
        ];
        for (expr, expected) in cases {
            assert_scalar_bool(&expr, &schema, &vals, &domain, expected);
        }
    });
}

#[test]
fn eq_and_neq_across_types_and_nulls() {
    with_z3_config(&Config::new(), || {
        let domain = text_domain_with(&["alpha", "beta"]);
        let alpha_id = domain.id_for_literal("alpha").expect("alpha must be interned");
        let schema = vec![
            col_meta(None, "num", SqlType::Int),
            col_meta(None, "flag", SqlType::Bool),
            col_meta(None, "label", SqlType::Text),
            col_meta(None, "null_int", SqlType::Int),
            col_meta(None, "null_bool", SqlType::Bool),
            col_meta(None, "null_text", SqlType::Text),
        ];
        let vals = vec![
            SymVal::Int(mk_int(false, 5)),
            SymVal::Bool(mk_bool(false, true)),
            SymVal::Text(mk_int(false, alpha_id)),
            SymVal::Int(mk_int(true, 5)),
            SymVal::Bool(mk_bool(true, true)),
            SymVal::Text(mk_int(true, alpha_id)),
        ];

        let cases = [
            (bin(BinaryOp::Eq, lit_int(5), lit_int(5)), TriBool::True),
            (bin(BinaryOp::Eq, lit_int(5), lit_int(6)), TriBool::False),
            (bin(BinaryOp::Neq, lit_int(5), lit_int(5)), TriBool::False),
            (bin(BinaryOp::Neq, lit_int(5), lit_int(6)), TriBool::True),
            (bin(BinaryOp::Eq, col_expr(None, "num"), lit_int(5)), TriBool::True),
            (bin(BinaryOp::Eq, lit_bool(true), lit_bool(true)), TriBool::True),
            (bin(BinaryOp::Neq, lit_bool(true), lit_bool(false)), TriBool::True),
            (bin(BinaryOp::Eq, col_expr(None, "flag"), lit_bool(true)), TriBool::True),
            (bin(BinaryOp::Eq, lit_text("alpha"), lit_text("alpha")), TriBool::True),
            (bin(BinaryOp::Eq, lit_text("alpha"), lit_text("beta")), TriBool::False),
            (bin(BinaryOp::Neq, col_expr(None, "label"), lit_text("beta")), TriBool::True),
            (bin(BinaryOp::Eq, lit_null(), lit_null()), TriBool::Unknown),
            (bin(BinaryOp::Neq, lit_null(), lit_int(5)), TriBool::Unknown),
            (bin(BinaryOp::Eq, lit_int(5), lit_null()), TriBool::Unknown),
            (bin(BinaryOp::Eq, col_expr(None, "null_int"), lit_int(5)), TriBool::Unknown),
            (bin(BinaryOp::Neq, col_expr(None, "null_bool"), lit_bool(true)), TriBool::Unknown),
            (bin(BinaryOp::Eq, col_expr(None, "null_text"), lit_text("alpha")), TriBool::Unknown),
        ];
        for (expr, expected) in cases {
            assert_scalar_bool(&expr, &schema, &vals, &domain, expected);
        }
    });
}

#[test]
fn uninterned_text_literal_returns_internal_invariant_not_solver_unknown() {
    with_z3_config(&Config::new(), || {
        let domain = text_domain_with(&["alpha"]);
        assert_invariant_err(&eval_scalar(&lit_text("gamma"), &[], &[], &domain));
        let uninterned_eq = bin(BinaryOp::Eq, lit_text("gamma"), lit_text("alpha"));
        assert_invariant_err(&eval_scalar(&uninterned_eq, &[], &[], &domain));
    });
}

#[test]
fn eval_predicate_filters_unknown_and_rejects_non_bool() {
    with_z3_config(&Config::new(), || {
        let domain = text_domain_with(&["alpha"]);
        let alpha_id = domain.id_for_literal("alpha").expect("alpha must be interned");
        let schema = vec![
            col_meta(None, "b_true", SqlType::Bool),
            col_meta(None, "b_false", SqlType::Bool),
            col_meta(None, "b_null_f", SqlType::Bool),
            col_meta(None, "b_null_t", SqlType::Bool),
            col_meta(None, "i_val", SqlType::Int),
            col_meta(None, "t_val", SqlType::Text),
        ];
        let vals = vec![
            SymVal::Bool(mk_bool(false, true)),
            SymVal::Bool(mk_bool(false, false)),
            SymVal::Bool(mk_bool(true, false)),
            SymVal::Bool(mk_bool(true, true)),
            SymVal::Int(mk_int(false, 1)),
            SymVal::Text(mk_int(false, alpha_id)),
        ];

        for (expr, expected) in [
            (lit_bool(true), true),
            (col_expr(None, "b_true"), true),
            (bin(BinaryOp::Eq, lit_int(5), lit_int(5)), true),
            (lit_bool(false), false),
            (col_expr(None, "b_false"), false),
            (lit_null(), false),
            (bin(BinaryOp::Eq, lit_null(), lit_null()), false),
            (col_expr(None, "b_null_f"), false),
            (col_expr(None, "b_null_t"), false),
        ] {
            assert_predicate_eq(&expr, &schema, &vals, &domain, expected);
        }

        for expr in
            [lit_int(1), col_expr(None, "i_val"), lit_text("alpha"), col_expr(None, "t_val")]
        {
            assert_invariant_err(&eval_predicate(&expr, &schema, &vals, &domain));
        }
    });
}

#[test]
fn is_null_and_is_not_null_are_always_two_valued() {
    with_z3_config(&Config::new(), || {
        let domain = text_domain_with(&["alpha"]);
        let alpha_id = domain.id_for_literal("alpha").expect("alpha must be interned");
        let schema = vec![
            col_meta(None, "i_val", SqlType::Int),
            col_meta(None, "i_null", SqlType::Int),
            col_meta(None, "b_val", SqlType::Bool),
            col_meta(None, "b_null", SqlType::Bool),
            col_meta(None, "t_val", SqlType::Text),
            col_meta(None, "t_null", SqlType::Text),
        ];
        let vals = vec![
            SymVal::Int(mk_int(false, 42)),
            SymVal::Int(mk_int(true, 42)),
            SymVal::Bool(mk_bool(false, false)),
            SymVal::Bool(mk_bool(true, true)),
            SymVal::Text(mk_int(false, alpha_id)),
            SymVal::null_of_type(SqlType::Text),
        ];

        for (expr, expect_null) in [
            (col_expr(None, "i_val"), false),
            (col_expr(None, "i_null"), true),
            (col_expr(None, "b_val"), false),
            (col_expr(None, "b_null"), true),
            (col_expr(None, "t_val"), false),
            (col_expr(None, "t_null"), true),
            (lit_int(0), false),
            (lit_bool(true), false),
            (lit_text("alpha"), false),
            (lit_null(), true),
        ] {
            assert_scalar_bool(
                &un(UnaryOp::IsNull, expr.clone()),
                &schema,
                &vals,
                &domain,
                tri_from_bool(expect_null),
            );
            assert_scalar_bool(
                &un(UnaryOp::IsNotNull, expr),
                &schema,
                &vals,
                &domain,
                tri_from_bool(!expect_null),
            );
        }
        assert_predicate_eq(&un(UnaryOp::IsNull, lit_null()), &schema, &vals, &domain, true);
        assert_predicate_eq(&un(UnaryOp::IsNotNull, lit_null()), &schema, &vals, &domain, false);
    });
}

#[test]
fn arithmetic_and_ordering_handle_values_and_null_propagation() {
    with_z3_config(&Config::new(), || {
        let domain = empty_domain();
        let schema = vec![col_meta(None, "null_int", SqlType::Int)];
        let vals = vec![SymVal::Int(mk_int(true, 9))];

        for (expr, expected) in [
            (bin(BinaryOp::Add, lit_int(3), lit_int(4)), Some(7)),
            (bin(BinaryOp::Add, lit_int(-5), lit_int(2)), Some(-3)),
            (bin(BinaryOp::Sub, lit_int(3), lit_int(10)), Some(-7)),
            (un(UnaryOp::Neg, lit_int(7)), Some(-7)),
            (un(UnaryOp::Neg, lit_int(-7)), Some(7)),
            (bin(BinaryOp::Add, col_expr(None, "null_int"), lit_int(1)), None),
            (bin(BinaryOp::Sub, lit_null(), lit_int(1)), None),
            (un(UnaryOp::Neg, col_expr(None, "null_int")), None),
            (un(UnaryOp::Neg, lit_null()), None),
        ] {
            assert_scalar_int(&expr, &schema, &vals, &domain, expected);
        }

        for (expr, expected) in [
            (bin(BinaryOp::Lt, lit_int(3), lit_int(5)), TriBool::True),
            (bin(BinaryOp::Lt, lit_int(5), lit_int(5)), TriBool::False),
            (bin(BinaryOp::Lte, lit_int(5), lit_int(5)), TriBool::True),
            (bin(BinaryOp::Gt, lit_int(5), lit_int(3)), TriBool::True),
            (bin(BinaryOp::Gte, lit_int(3), lit_int(5)), TriBool::False),
            (bin(BinaryOp::Lt, col_expr(None, "null_int"), lit_int(5)), TriBool::Unknown),
            (bin(BinaryOp::Lte, lit_int(5), lit_null()), TriBool::Unknown),
            (bin(BinaryOp::Gt, lit_null(), lit_null()), TriBool::Unknown),
            (bin(BinaryOp::Gte, lit_null(), lit_int(5)), TriBool::Unknown),
        ] {
            assert_scalar_bool(&expr, &schema, &vals, &domain, expected);
        }
    });
}

#[test]
fn scalar_operator_mismatches_column_resolution_and_symbolic_eq() {
    with_z3_config(&Config::new(), || {
        let domain = text_domain_with(&["hello"]);
        let hello_id = domain.id_for_literal("hello").expect("hello must be interned");
        let schema = vec![
            col_meta(Some("orders"), "amount", SqlType::Int),
            col_meta(Some("orders"), "paid", SqlType::Bool),
            col_meta(Some("orders"), "label", SqlType::Text),
        ];
        let vals = vec![
            SymVal::Int(mk_int(false, 25)),
            SymVal::Bool(mk_bool(false, true)),
            SymVal::Text(mk_int(false, hello_id)),
        ];

        assert_scalar_int(&col_expr(Some("orders"), "amount"), &schema, &vals, &domain, Some(25));
        assert_scalar_bool(&col_expr(None, "paid"), &schema, &vals, &domain, TriBool::True);
        assert_scalar_text(&col_expr(None, "label"), &schema, &vals, &domain, Some(hello_id));
        assert!(eval_scalar(&lit_null(), &schema, &vals, &domain).expect("null").is_none());

        for expr in [
            bin(BinaryOp::Eq, lit_int(1), lit_bool(true)),
            bin(BinaryOp::Add, lit_null(), lit_bool(true)),
            bin(BinaryOp::Lt, lit_text("hello"), lit_null()),
            bin(BinaryOp::And, lit_null(), lit_int(5)),
            un(UnaryOp::Neg, lit_bool(true)),
            un(UnaryOp::Not, lit_int(5)),
            col_expr(None, "missing"),
            col_expr(Some("other"), "amount"),
        ] {
            assert_invariant_err(&eval_scalar(&expr, &schema, &vals, &domain));
        }

        let x = SymInt { is_null: Bool::new_const("x_null"), val: Int::new_const("x_val") };
        let y = SymInt { is_null: Bool::new_const("y_null"), val: Int::new_const("y_val") };
        let sym_schema = vec![col_meta(None, "x", SqlType::Int), col_meta(None, "y", SqlType::Int)];
        let sym_vals = vec![SymVal::Int(x.clone()), SymVal::Int(y.clone())];
        let eq_pred = eval_predicate(
            &bin(BinaryOp::Eq, col_expr(None, "x"), col_expr(None, "y")),
            &sym_schema,
            &sym_vals,
            &domain,
        )
        .expect("x = y predicate");
        let solver = Solver::new();
        solver.assert(&eq_pred);
        solver.assert(Bool::or(&[&x.is_null, &y.is_null]));
        assert_eq!(solver.check(), SatResult::Unsat);
    });
}
