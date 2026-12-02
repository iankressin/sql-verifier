use ir::{BinaryOp, Literal, ScalarExpression, UnaryOp};
use z3::ast::{Bool, Int};

use crate::error::SolverError;
use crate::sym::{SymBool, SymInt, SymRow, SymText, SymVal};
use crate::text_domain::TextDomain;

#[derive(Clone, Copy)]
enum LogicalOp {
    And,
    Or,
}

#[derive(Clone, Copy)]
enum EqOp {
    Eq,
    Neq,
}

#[derive(Clone, Copy)]
enum OrderingOp {
    Lt,
    Lte,
    Gt,
    Gte,
}

#[derive(Clone, Copy)]
enum ArithOp {
    Add,
    Sub,
}

#[must_use]
pub(crate) fn z3_and(terms: &[Bool]) -> Bool {
    match terms {
        [] => Bool::from_bool(true),
        [only] => only.clone(),
        many => {
            let refs: Vec<&Bool> = many.iter().collect();
            Bool::and(&refs)
        }
    }
}

#[must_use]
pub(crate) fn z3_or(terms: &[Bool]) -> Bool {
    match terms {
        [] => Bool::from_bool(false),
        [only] => only.clone(),
        many => {
            let refs: Vec<&Bool> = many.iter().collect();
            Bool::or(&refs)
        }
    }
}

#[must_use]
pub(crate) fn z3_sum_ints(terms: &[Int]) -> Int {
    match terms {
        [] => Int::from_i64(0),
        [only] => only.clone(),
        many => {
            let refs: Vec<&Int> = many.iter().collect();
            Int::add(&refs)
        }
    }
}

#[must_use]
pub(crate) fn is_true(b: &SymBool) -> Bool {
    Bool::and(&[&b.is_null.not(), &b.val])
}

#[must_use]
pub(crate) fn is_false(b: &SymBool) -> Bool {
    Bool::and(&[&b.is_null.not(), &b.val.not()])
}

// SQL 3-valued logic: NOT UNKNOWN evaluates to UNKNOWN.
#[must_use]
pub(crate) fn kleene_not(a: &SymBool) -> SymBool {
    SymBool { is_null: a.is_null.clone(), val: a.val.not() }
}

// SQL 3-valued logic: FALSE AND UNKNOWN is FALSE; TRUE AND UNKNOWN is UNKNOWN.
#[must_use]
pub(crate) fn kleene_and(a: &SymBool, b: &SymBool) -> SymBool {
    let def_false = Bool::or(&[&is_false(a), &is_false(b)]);
    let def_true = Bool::and(&[&is_true(a), &is_true(b)]);
    let is_null = Bool::and(&[&def_false.not(), &def_true.not()]);
    SymBool { is_null, val: def_true }
}

// SQL 3-valued logic: TRUE OR UNKNOWN is TRUE; FALSE OR UNKNOWN is UNKNOWN.
#[must_use]
pub(crate) fn kleene_or(a: &SymBool, b: &SymBool) -> SymBool {
    let def_true = Bool::or(&[&is_true(a), &is_true(b)]);
    let def_false = Bool::and(&[&is_false(a), &is_false(b)]);
    let is_null = Bool::and(&[&def_true.not(), &def_false.not()]);
    SymBool { is_null, val: def_true }
}

// SQL IS NOT DISTINCT FROM treats NULL as equal to NULL and yields 2-valued TRUE or FALSE.
pub(crate) fn sym_is_not_distinct_from(a: &SymVal, b: &SymVal) -> Result<Bool, SolverError> {
    match (a, b) {
        (SymVal::Int(left_int), SymVal::Int(right_int)) => Ok(both_null_or_equal(
            &left_int.is_null,
            &right_int.is_null,
            &left_int.val.eq(&right_int.val),
        )),
        (SymVal::Bool(left_bool), SymVal::Bool(right_bool)) => Ok(both_null_or_equal(
            &left_bool.is_null,
            &right_bool.is_null,
            &left_bool.val.eq(&right_bool.val),
        )),
        (SymVal::Text(left_text), SymVal::Text(right_text)) => Ok(both_null_or_equal(
            &left_text.is_null,
            &right_text.is_null,
            &left_text.val.eq(&right_text.val),
        )),
        (SymVal::UntypedNull, SymVal::UntypedNull) => Ok(Bool::from_bool(true)),
        (SymVal::UntypedNull, SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_)) => {
            Ok(b.is_null_bool())
        }
        (SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_), SymVal::UntypedNull) => {
            Ok(a.is_null_bool())
        }
        (SymVal::Int(_), SymVal::Bool(_) | SymVal::Text(_))
        | (SymVal::Bool(_), SymVal::Int(_) | SymVal::Text(_))
        | (SymVal::Text(_), SymVal::Int(_) | SymVal::Bool(_)) => {
            Err(type_mismatch(a.type_name(), b.type_name()))
        }
    }
}

pub(crate) fn eval_scalar(
    expr: &ScalarExpression,
    row: &SymRow,
    text_domain: &TextDomain,
) -> Result<SymVal, SolverError> {
    match expr {
        ScalarExpression::Column(col_ref) => Ok(row.resolve(col_ref)?.val.clone()),
        ScalarExpression::Literal(lit) => eval_literal(lit, text_domain),
        ScalarExpression::Unary { op, expr: inner } => {
            let val = eval_scalar(inner, row, text_domain)?;
            eval_unary(*op, val)
        }
        ScalarExpression::Binary { op, left, right } => {
            let left_val = eval_scalar(left, row, text_domain)?;
            let right_val = eval_scalar(right, row, text_domain)?;
            eval_binary(*op, left_val, right_val)
        }
    }
}

// SQL 3-valued logic: WHERE and JOIN ON treat UNKNOWN (NULL) as FALSE and filter out the row.
pub(crate) fn eval_predicate(
    expr: &ScalarExpression,
    row: &SymRow,
    text_domain: &TextDomain,
) -> Result<Bool, SolverError> {
    let val = eval_scalar(expr, row, text_domain)?;
    match val {
        SymVal::Bool(sym_bool) => Ok(is_true(&sym_bool)),
        SymVal::UntypedNull => Ok(Bool::from_bool(false)),
        SymVal::Int(_) | SymVal::Text(_) => Err(type_mismatch("BOOL", val.type_name())),
    }
}

fn both_null_or_equal(left_null: &Bool, right_null: &Bool, vals_eq: &Bool) -> Bool {
    let both_null = Bool::and(&[left_null, right_null]);
    let both_present_and_eq = Bool::and(&[&left_null.not(), &right_null.not(), vals_eq]);
    Bool::or(&[&both_null, &both_present_and_eq])
}

fn eval_literal(lit: &Literal, text_domain: &TextDomain) -> Result<SymVal, SolverError> {
    match lit {
        Literal::Null => Ok(SymVal::UntypedNull),
        Literal::Int(value) => {
            Ok(SymVal::Int(SymInt { is_null: Bool::from_bool(false), val: Int::from_i64(*value) }))
        }
        Literal::Bool(value) => Ok(SymVal::Bool(SymBool {
            is_null: Bool::from_bool(false),
            val: Bool::from_bool(*value),
        })),
        Literal::Text(text) => {
            let Some(id) = text_domain.id_for_literal(text) else {
                return Err(SolverError::SolverUnknown {
                    reason: format!("text literal '{text}' is missing from text domain"),
                });
            };
            Ok(SymVal::Text(SymText { is_null: Bool::from_bool(false), val: Int::from_i64(id) }))
        }
    }
}

fn eval_unary(op: UnaryOp, val: SymVal) -> Result<SymVal, SolverError> {
    match op {
        // SQL IS NULL and IS NOT NULL always evaluate to 2-valued TRUE or FALSE, never NULL.
        UnaryOp::IsNull => {
            Ok(SymVal::Bool(SymBool { is_null: Bool::from_bool(false), val: val.is_null_bool() }))
        }
        UnaryOp::IsNotNull => Ok(SymVal::Bool(SymBool {
            is_null: Bool::from_bool(false),
            val: val.is_null_bool().not(),
        })),
        UnaryOp::Not => {
            let sym_bool = coerce_bool(val)?;
            Ok(SymVal::Bool(kleene_not(&sym_bool)))
        }
        UnaryOp::Neg => {
            let sym_int = coerce_int(val)?;
            Ok(SymVal::Int(SymInt { is_null: sym_int.is_null, val: sym_int.val.unary_minus() }))
        }
    }
}

fn eval_binary(op: BinaryOp, left: SymVal, right: SymVal) -> Result<SymVal, SolverError> {
    match op {
        BinaryOp::And => eval_logical(LogicalOp::And, left, right),
        BinaryOp::Or => eval_logical(LogicalOp::Or, left, right),
        BinaryOp::Eq => eval_eq(EqOp::Eq, &left, &right),
        BinaryOp::Neq => eval_eq(EqOp::Neq, &left, &right),
        BinaryOp::Lt => eval_ordering(OrderingOp::Lt, left, right),
        BinaryOp::Lte => eval_ordering(OrderingOp::Lte, left, right),
        BinaryOp::Gt => eval_ordering(OrderingOp::Gt, left, right),
        BinaryOp::Gte => eval_ordering(OrderingOp::Gte, left, right),
        BinaryOp::Add => eval_arith(ArithOp::Add, left, right),
        BinaryOp::Sub => eval_arith(ArithOp::Sub, left, right),
    }
}

fn eval_logical(op: LogicalOp, left: SymVal, right: SymVal) -> Result<SymVal, SolverError> {
    let left_bool = coerce_bool(left)?;
    let right_bool = coerce_bool(right)?;
    let result = match op {
        LogicalOp::And => kleene_and(&left_bool, &right_bool),
        LogicalOp::Or => kleene_or(&left_bool, &right_bool),
    };
    Ok(SymVal::Bool(result))
}

fn eval_eq(op: EqOp, left: &SymVal, right: &SymVal) -> Result<SymVal, SolverError> {
    // SQL 3-valued logic: comparing with NULL using = or != evaluates to UNKNOWN.
    match (left, right) {
        (SymVal::Int(left_int), SymVal::Int(right_int)) => Ok(SymVal::Bool(SymBool {
            is_null: Bool::or(&[&left_int.is_null, &right_int.is_null]),
            val: compare_int_eq(op, &left_int.val, &right_int.val),
        })),
        (SymVal::Bool(left_bool), SymVal::Bool(right_bool)) => Ok(SymVal::Bool(SymBool {
            is_null: Bool::or(&[&left_bool.is_null, &right_bool.is_null]),
            val: compare_bool_eq(op, &left_bool.val, &right_bool.val),
        })),
        (SymVal::Text(left_text), SymVal::Text(right_text)) => Ok(SymVal::Bool(SymBool {
            is_null: Bool::or(&[&left_text.is_null, &right_text.is_null]),
            val: compare_int_eq(op, &left_text.val, &right_text.val),
        })),
        (
            SymVal::UntypedNull,
            SymVal::UntypedNull | SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_),
        )
        | (SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_), SymVal::UntypedNull) => {
            Ok(SymVal::Bool(SymBool::null()))
        }
        (SymVal::Int(_), SymVal::Bool(_) | SymVal::Text(_))
        | (SymVal::Bool(_), SymVal::Int(_) | SymVal::Text(_))
        | (SymVal::Text(_), SymVal::Int(_) | SymVal::Bool(_)) => {
            Err(type_mismatch(left.type_name(), right.type_name()))
        }
    }
}

fn compare_int_eq(op: EqOp, left: &Int, right: &Int) -> Bool {
    match op {
        EqOp::Eq => left.eq(right),
        EqOp::Neq => left.ne(right),
    }
}

fn compare_bool_eq(op: EqOp, left: &Bool, right: &Bool) -> Bool {
    match op {
        EqOp::Eq => left.eq(right),
        EqOp::Neq => left.ne(right),
    }
}

fn eval_ordering(op: OrderingOp, left: SymVal, right: SymVal) -> Result<SymVal, SolverError> {
    let left_opt = expect_int_or_null(left)?;
    let right_opt = expect_int_or_null(right)?;
    let (Some(left_int), Some(right_int)) = (left_opt, right_opt) else {
        // SQL 3-valued logic: ordering comparisons with NULL evaluate to UNKNOWN.
        return Ok(SymVal::Bool(SymBool::null()));
    };
    let val = match op {
        OrderingOp::Lt => left_int.val.lt(&right_int.val),
        OrderingOp::Lte => left_int.val.le(&right_int.val),
        OrderingOp::Gt => left_int.val.gt(&right_int.val),
        OrderingOp::Gte => left_int.val.ge(&right_int.val),
    };
    Ok(SymVal::Bool(SymBool { is_null: Bool::or(&[&left_int.is_null, &right_int.is_null]), val }))
}

fn eval_arith(op: ArithOp, left: SymVal, right: SymVal) -> Result<SymVal, SolverError> {
    let left_opt = expect_int_or_null(left)?;
    let right_opt = expect_int_or_null(right)?;
    let (Some(left_int), Some(right_int)) = (left_opt, right_opt) else {
        // SQL arithmetic propagates NULL: adding or subtracting NULL evaluates to NULL.
        return Ok(SymVal::Int(SymInt::null()));
    };
    let val = match op {
        ArithOp::Add => &left_int.val + &right_int.val,
        ArithOp::Sub => &left_int.val - &right_int.val,
    };
    Ok(SymVal::Int(SymInt { is_null: Bool::or(&[&left_int.is_null, &right_int.is_null]), val }))
}

fn coerce_bool(val: SymVal) -> Result<SymBool, SolverError> {
    match val {
        SymVal::Bool(sym_bool) => Ok(sym_bool),
        SymVal::UntypedNull => Ok(SymBool::null()),
        SymVal::Int(_) | SymVal::Text(_) => Err(type_mismatch("BOOL", val.type_name())),
    }
}

fn coerce_int(val: SymVal) -> Result<SymInt, SolverError> {
    match val {
        SymVal::Int(sym_int) => Ok(sym_int),
        SymVal::UntypedNull => Ok(SymInt::null()),
        SymVal::Bool(_) | SymVal::Text(_) => Err(type_mismatch("INT", val.type_name())),
    }
}

fn expect_int_or_null(val: SymVal) -> Result<Option<SymInt>, SolverError> {
    match val {
        SymVal::Int(sym_int) => Ok(Some(sym_int)),
        SymVal::UntypedNull => Ok(None),
        SymVal::Bool(_) | SymVal::Text(_) => Err(type_mismatch("INT", val.type_name())),
    }
}

fn type_mismatch(expected: &str, actual: &str) -> SolverError {
    SolverError::TypeMismatch { expected: expected.to_owned(), actual: actual.to_owned() }
}

#[cfg(test)]
mod tests {
    use ir::{
        BinaryOp, ColumnName, ColumnRef, Literal, RelationalExpression, ScalarExpression, SqlType,
        TableName, UnaryOp,
    };
    use z3::ast::{Bool, Int};
    use z3::{Config, SatResult, Solver, with_z3_config};

    use crate::error::SolverError;
    use crate::sym::{SymBool, SymCol, SymInt, SymRow, SymText, SymVal};
    use crate::text_domain::TextDomain;

    use super::{
        eval_predicate, eval_scalar, is_false, is_true, kleene_and, kleene_not, kleene_or,
        sym_is_not_distinct_from, z3_and, z3_or, z3_sum_ints,
    };

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum TriBool {
        True,
        False,
        Unknown,
    }

    const KLEENE_INPUTS: [(bool, bool, TriBool); 4] = [
        (false, true, TriBool::True),
        (false, false, TriBool::False),
        (true, false, TriBool::Unknown),
        (true, true, TriBool::Unknown),
    ];

    fn eval_z3_bool(ast: &Bool) -> bool {
        let solver = Solver::new();
        assert_eq!(solver.check(), SatResult::Sat);
        let model = solver.get_model().expect("satisfiable solver must yield a model");
        let value =
            model.eval(ast, true).and_then(|evaluated| evaluated.as_bool()).expect("bool model");
        let uniqueness = Solver::new();
        uniqueness.assert(if value { ast.not() } else { ast.clone() });
        assert_eq!(uniqueness.check(), SatResult::Unsat);
        value
    }

    fn eval_z3_int(ast: &Int) -> i64 {
        let solver = Solver::new();
        assert_eq!(solver.check(), SatResult::Sat);
        let model = solver.get_model().expect("satisfiable solver must yield a model");
        let value =
            model.eval(ast, true).and_then(|evaluated| evaluated.as_i64()).expect("int model");
        let uniqueness = Solver::new();
        uniqueness.assert(ast.eq(Int::from_i64(value)).not());
        assert_eq!(uniqueness.check(), SatResult::Unsat);
        value
    }

    fn mk_bool(is_null: bool, val: bool) -> SymBool {
        SymBool { is_null: Bool::from_bool(is_null), val: Bool::from_bool(val) }
    }

    fn mk_int(is_null: bool, val: i64) -> SymInt {
        SymInt { is_null: Bool::from_bool(is_null), val: Int::from_i64(val) }
    }

    fn mk_text(is_null: bool, val: i64) -> SymText {
        SymText { is_null: Bool::from_bool(is_null), val: Int::from_i64(val) }
    }

    fn mk_col(qualifier: Option<&str>, name: &str, ty: SqlType, val: SymVal) -> SymCol {
        SymCol { qualifier: qualifier.map(TableName::new), name: ColumnName::new(name), ty, val }
    }

    fn empty_row() -> SymRow {
        SymRow { present: Bool::from_bool(true), cols: Vec::new() }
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

    fn expected_and(lhs: TriBool, rhs: TriBool) -> TriBool {
        match (lhs, rhs) {
            (TriBool::False, TriBool::True | TriBool::False | TriBool::Unknown)
            | (TriBool::True | TriBool::Unknown, TriBool::False) => TriBool::False,
            (TriBool::True, TriBool::True) => TriBool::True,
            (TriBool::True, TriBool::Unknown)
            | (TriBool::Unknown, TriBool::True | TriBool::Unknown) => TriBool::Unknown,
        }
    }

    fn expected_or(lhs: TriBool, rhs: TriBool) -> TriBool {
        match (lhs, rhs) {
            (TriBool::True, TriBool::True | TriBool::False | TriBool::Unknown)
            | (TriBool::False | TriBool::Unknown, TriBool::True) => TriBool::True,
            (TriBool::False, TriBool::False) => TriBool::False,
            (TriBool::False, TriBool::Unknown)
            | (TriBool::Unknown, TriBool::False | TriBool::Unknown) => TriBool::Unknown,
        }
    }

    fn expected_not(input: TriBool) -> TriBool {
        match input {
            TriBool::True => TriBool::False,
            TriBool::False => TriBool::True,
            TriBool::Unknown => TriBool::Unknown,
        }
    }

    fn assert_sym_bool(actual: &SymBool, expected: TriBool) {
        let expected_is_null = expected == TriBool::Unknown;
        let expected_is_true = expected == TriBool::True;
        let expected_is_false = expected == TriBool::False;
        assert_eq!(eval_z3_bool(&actual.is_null), expected_is_null);
        assert_eq!(eval_z3_bool(&is_true(actual)), expected_is_true);
        assert_eq!(eval_z3_bool(&is_false(actual)), expected_is_false);
        if !expected_is_null {
            assert_eq!(eval_z3_bool(&actual.val), expected_is_true);
        }
    }

    fn assert_kleene_binary(actual: &SymBool, expected: TriBool) {
        assert_sym_bool(actual, expected);
        assert_eq!(eval_z3_bool(&actual.val), expected == TriBool::True);
    }

    fn assert_sym_int(actual: &SymInt, expected: Option<i64>) {
        assert_eq!(eval_z3_bool(&actual.is_null), expected.is_none());
        if let Some(expected_val) = expected {
            assert_eq!(eval_z3_int(&actual.val), expected_val);
        }
    }

    fn assert_sym_text(actual: &SymText, expected: Option<i64>) {
        assert_eq!(eval_z3_bool(&actual.is_null), expected.is_none());
        if let Some(expected_id) = expected {
            assert_eq!(eval_z3_int(&actual.val), expected_id);
        }
    }

    fn assert_scalar_bool(
        expr: &ScalarExpression,
        row: &SymRow,
        domain: &TextDomain,
        expected: TriBool,
    ) {
        let val = eval_scalar(expr, row, domain).expect("expected Ok(SymVal::Bool)");
        match val {
            SymVal::Bool(sym) => assert_sym_bool(&sym, expected),
            SymVal::Int(_) | SymVal::Text(_) | SymVal::UntypedNull => {
                panic!("expected SymVal::Bool, got {}", val.type_name());
            }
        }
    }

    fn assert_scalar_int(
        expr: &ScalarExpression,
        row: &SymRow,
        domain: &TextDomain,
        expected: Option<i64>,
    ) {
        let val = eval_scalar(expr, row, domain).expect("expected Ok(SymVal::Int)");
        match val {
            SymVal::Int(sym) => assert_sym_int(&sym, expected),
            SymVal::Bool(_) | SymVal::Text(_) | SymVal::UntypedNull => {
                panic!("expected SymVal::Int, got {}", val.type_name());
            }
        }
    }

    fn assert_scalar_text(
        expr: &ScalarExpression,
        row: &SymRow,
        domain: &TextDomain,
        expected: Option<i64>,
    ) {
        let val = eval_scalar(expr, row, domain).expect("expected Ok(SymVal::Text)");
        match val {
            SymVal::Text(sym) => assert_sym_text(&sym, expected),
            SymVal::Int(_) | SymVal::Bool(_) | SymVal::UntypedNull => {
                panic!("expected SymVal::Text, got {}", val.type_name());
            }
        }
    }

    fn assert_predicate_eq(
        expr: &ScalarExpression,
        row: &SymRow,
        domain: &TextDomain,
        expected: bool,
    ) {
        let pred = eval_predicate(expr, row, domain).expect("expected Ok predicate");
        assert_eq!(eval_z3_bool(&pred), expected);
    }

    fn assert_type_mismatch<T>(result: &Result<T, SolverError>) {
        match result {
            Ok(_) => panic!("expected TypeMismatch, got Ok"),
            Err(SolverError::TypeMismatch { .. }) => {}
            Err(
                other @ (SolverError::Ir(_)
                | SolverError::UnknownTable(_)
                | SolverError::UnknownColumn(_)
                | SolverError::AmbiguousColumn(_)
                | SolverError::ModelMissing
                | SolverError::ModelEvaluationFailed { .. }
                | SolverError::IntegerParseFailed { .. }
                | SolverError::SolverUnknown { .. }),
            ) => panic!("expected TypeMismatch, got {other:?}"),
        }
    }

    fn assert_solver_unknown<T>(result: &Result<T, SolverError>) {
        match result {
            Ok(_) => panic!("expected SolverUnknown, got Ok"),
            Err(SolverError::SolverUnknown { .. }) => {}
            Err(
                other @ (SolverError::Ir(_)
                | SolverError::UnknownTable(_)
                | SolverError::UnknownColumn(_)
                | SolverError::AmbiguousColumn(_)
                | SolverError::TypeMismatch { .. }
                | SolverError::ModelMissing
                | SolverError::ModelEvaluationFailed { .. }
                | SolverError::IntegerParseFailed { .. }),
            ) => panic!("expected SolverUnknown, got {other:?}"),
        }
    }

    fn assert_unknown_column<T>(result: &Result<T, SolverError>, expected: &ColumnRef) {
        match result {
            Ok(_) => panic!("expected UnknownColumn({expected:?}), got Ok"),
            Err(err) => assert_eq!(err, &SolverError::UnknownColumn(expected.clone())),
        }
    }

    fn assert_indf(lhs: &SymVal, rhs: &SymVal, expected: bool) {
        let result = sym_is_not_distinct_from(lhs, rhs).expect("expected Ok Bool");
        assert_eq!(eval_z3_bool(&result), expected);
    }

    fn assert_indf_mismatch(lhs: &SymVal, rhs: &SymVal) {
        let result = sym_is_not_distinct_from(lhs, rhs);
        assert_type_mismatch(&result);
    }

    #[test]
    fn is_true_and_is_false_handle_all_sym_bool_states() {
        with_z3_config(&Config::new(), || {
            for (is_null, val, kind) in KLEENE_INPUTS {
                let sym = mk_bool(is_null, val);
                assert_eq!(eval_z3_bool(&is_true(&sym)), kind == TriBool::True);
                assert_eq!(eval_z3_bool(&is_false(&sym)), kind == TriBool::False);
            }
            assert_sym_bool(&SymBool::null(), TriBool::Unknown);
        });
    }

    fn assert_kleene_table(
        op: fn(&SymBool, &SymBool) -> SymBool,
        expected: fn(TriBool, TriBool) -> TriBool,
    ) {
        for (left_null, left_val, left_kind) in KLEENE_INPUTS {
            for (right_null, right_val, right_kind) in KLEENE_INPUTS {
                let lhs = mk_bool(left_null, left_val);
                let rhs = mk_bool(right_null, right_val);
                let actual = op(&lhs, &rhs);
                assert_kleene_binary(&actual, expected(left_kind, right_kind));
            }
        }
    }

    fn tri_from_bool(value: bool) -> TriBool {
        if value { TriBool::True } else { TriBool::False }
    }

    fn assert_ordering_null_propagation(op: BinaryOp, row: &SymRow, domain: &TextDomain) {
        let null_col = col_expr(None, "null_int");
        let null_exprs = [
            bin(op, null_col.clone(), lit_int(5)),
            bin(op, lit_int(5), null_col.clone()),
            bin(op, null_col.clone(), null_col),
            bin(op, lit_null(), lit_int(5)),
            bin(op, lit_int(5), lit_null()),
            bin(op, lit_null(), lit_null()),
        ];
        for expr in null_exprs {
            assert_scalar_bool(&expr, row, domain, TriBool::Unknown);
        }
    }

    #[test]
    fn kleene_and_exhaustive_truth_table() {
        with_z3_config(&Config::new(), || {
            assert_kleene_table(kleene_and, expected_and);
            let row = empty_row();
            let domain = empty_domain();
            let cases = [
                (bin(BinaryOp::And, lit_bool(true), lit_null()), TriBool::Unknown),
                (bin(BinaryOp::And, lit_null(), lit_bool(true)), TriBool::Unknown),
                (bin(BinaryOp::And, lit_bool(false), lit_null()), TriBool::False),
                (bin(BinaryOp::And, lit_null(), lit_bool(false)), TriBool::False),
                (bin(BinaryOp::And, lit_null(), lit_null()), TriBool::Unknown),
            ];
            for (expr, expected) in cases {
                assert_scalar_bool(&expr, &row, &domain, expected);
            }
        });
    }

    #[test]
    fn kleene_or_exhaustive_truth_table() {
        with_z3_config(&Config::new(), || {
            assert_kleene_table(kleene_or, expected_or);
            let row = empty_row();
            let domain = empty_domain();
            let cases = [
                (bin(BinaryOp::Or, lit_bool(true), lit_null()), TriBool::True),
                (bin(BinaryOp::Or, lit_null(), lit_bool(true)), TriBool::True),
                (bin(BinaryOp::Or, lit_bool(false), lit_null()), TriBool::Unknown),
                (bin(BinaryOp::Or, lit_null(), lit_bool(false)), TriBool::Unknown),
                (bin(BinaryOp::Or, lit_null(), lit_null()), TriBool::Unknown),
            ];
            for (expr, expected) in cases {
                assert_scalar_bool(&expr, &row, &domain, expected);
            }
        });
    }

    #[test]
    fn kleene_not_exhaustive_truth_table() {
        with_z3_config(&Config::new(), || {
            for (is_null, val, kind) in KLEENE_INPUTS {
                let actual = kleene_not(&mk_bool(is_null, val));
                assert_sym_bool(&actual, expected_not(kind));
                assert_eq!(eval_z3_bool(&actual.val), !val);
            }
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    mk_col(None, "unk_false", SqlType::Bool, SymVal::Bool(mk_bool(true, false))),
                    mk_col(None, "unk_true", SqlType::Bool, SymVal::Bool(mk_bool(true, true))),
                ],
            };
            let domain = empty_domain();
            let cases = [
                (un(UnaryOp::Not, lit_bool(true)), TriBool::False),
                (un(UnaryOp::Not, lit_bool(false)), TriBool::True),
                (un(UnaryOp::Not, lit_null()), TriBool::Unknown),
                (un(UnaryOp::Not, col_expr(None, "unk_false")), TriBool::Unknown),
                (un(UnaryOp::Not, col_expr(None, "unk_true")), TriBool::Unknown),
            ];
            for (expr, expected) in cases {
                assert_scalar_bool(&expr, &row, &domain, expected);
            }
        });
    }

    #[test]
    fn eq_and_neq_non_null_across_int_bool_and_text() {
        with_z3_config(&Config::new(), || {
            let domain = text_domain_with(&["alpha", "beta"]);
            let alpha_id = domain.id_for_literal("alpha").expect("alpha must be interned");
            let beta_id = domain.id_for_literal("beta").expect("beta must be interned");
            assert_ne!(alpha_id, beta_id);
            assert_eq!(domain.id_for_literal("gamma"), None);

            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    mk_col(None, "num", SqlType::Int, SymVal::Int(mk_int(false, 5))),
                    mk_col(None, "flag", SqlType::Bool, SymVal::Bool(mk_bool(false, true))),
                    mk_col(None, "label", SqlType::Text, SymVal::Text(mk_text(false, alpha_id))),
                ],
            };
            let cases = [
                (bin(BinaryOp::Eq, lit_int(5), lit_int(5)), TriBool::True),
                (bin(BinaryOp::Eq, lit_int(5), lit_int(6)), TriBool::False),
                (bin(BinaryOp::Neq, lit_int(5), lit_int(5)), TriBool::False),
                (bin(BinaryOp::Neq, lit_int(5), lit_int(6)), TriBool::True),
                (bin(BinaryOp::Eq, col_expr(None, "num"), lit_int(5)), TriBool::True),
                (bin(BinaryOp::Eq, lit_bool(true), lit_bool(true)), TriBool::True),
                (bin(BinaryOp::Eq, lit_bool(true), lit_bool(false)), TriBool::False),
                (bin(BinaryOp::Neq, lit_bool(true), lit_bool(false)), TriBool::True),
                (bin(BinaryOp::Neq, lit_bool(false), lit_bool(false)), TriBool::False),
                (bin(BinaryOp::Eq, col_expr(None, "flag"), lit_bool(true)), TriBool::True),
                (bin(BinaryOp::Eq, lit_text("alpha"), lit_text("alpha")), TriBool::True),
                (bin(BinaryOp::Eq, lit_text("alpha"), lit_text("beta")), TriBool::False),
                (bin(BinaryOp::Neq, lit_text("alpha"), lit_text("beta")), TriBool::True),
                (bin(BinaryOp::Neq, lit_text("alpha"), lit_text("alpha")), TriBool::False),
                (bin(BinaryOp::Eq, col_expr(None, "label"), lit_text("alpha")), TriBool::True),
                (bin(BinaryOp::Eq, col_expr(None, "label"), lit_text("beta")), TriBool::False),
                (bin(BinaryOp::Neq, col_expr(None, "label"), lit_text("beta")), TriBool::True),
            ];
            for (expr, expected) in cases {
                assert_scalar_bool(&expr, &row, &domain, expected);
            }
        });
    }

    #[test]
    fn eq_and_neq_with_nulls_yield_unknown() {
        with_z3_config(&Config::new(), || {
            let domain = text_domain_with(&["alpha"]);
            let alpha_id = domain.id_for_literal("alpha").expect("alpha must be interned");
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    mk_col(None, "null_int", SqlType::Int, SymVal::Int(mk_int(true, 5))),
                    mk_col(None, "null_bool", SqlType::Bool, SymVal::Bool(mk_bool(true, true))),
                    mk_col(None, "null_text", SqlType::Text, SymVal::Text(mk_text(true, alpha_id))),
                ],
            };
            let cases = [
                bin(BinaryOp::Eq, lit_null(), lit_null()),
                bin(BinaryOp::Neq, lit_null(), lit_null()),
                bin(BinaryOp::Neq, lit_null(), lit_int(5)),
                bin(BinaryOp::Eq, lit_int(5), lit_null()),
                bin(BinaryOp::Eq, lit_null(), lit_bool(true)),
                bin(BinaryOp::Neq, lit_bool(false), lit_null()),
                bin(BinaryOp::Eq, lit_null(), lit_text("alpha")),
                bin(BinaryOp::Neq, lit_text("alpha"), lit_null()),
                bin(BinaryOp::Eq, col_expr(None, "null_int"), lit_int(5)),
                bin(BinaryOp::Neq, col_expr(None, "null_int"), lit_int(5)),
                bin(BinaryOp::Eq, col_expr(None, "null_int"), col_expr(None, "null_int")),
                bin(BinaryOp::Eq, col_expr(None, "null_int"), lit_null()),
                bin(BinaryOp::Eq, col_expr(None, "null_bool"), lit_bool(true)),
                bin(BinaryOp::Neq, col_expr(None, "null_bool"), lit_bool(true)),
                bin(BinaryOp::Eq, col_expr(None, "null_text"), lit_text("alpha")),
                bin(BinaryOp::Neq, col_expr(None, "null_text"), lit_text("alpha")),
            ];
            for expr in cases {
                assert_scalar_bool(&expr, &row, &domain, TriBool::Unknown);
            }
        });
    }

    #[test]
    fn eq_and_neq_type_mismatches_and_uninterned_text_error() {
        with_z3_config(&Config::new(), || {
            let domain = text_domain_with(&["alpha"]);
            let row = empty_row();
            let mismatches = [
                bin(BinaryOp::Eq, lit_int(1), lit_bool(true)),
                bin(BinaryOp::Neq, lit_int(1), lit_bool(true)),
                bin(BinaryOp::Eq, lit_int(1), lit_text("alpha")),
                bin(BinaryOp::Neq, lit_int(1), lit_text("alpha")),
                bin(BinaryOp::Eq, lit_bool(true), lit_text("alpha")),
                bin(BinaryOp::Neq, lit_bool(false), lit_text("alpha")),
                bin(BinaryOp::Eq, lit_bool(true), lit_int(1)),
                bin(BinaryOp::Eq, lit_text("alpha"), lit_int(1)),
                bin(BinaryOp::Neq, lit_text("alpha"), lit_bool(false)),
            ];
            for expr in mismatches {
                assert_type_mismatch(&eval_scalar(&expr, &row, &domain));
            }
            assert_solver_unknown(&eval_scalar(&lit_text("gamma"), &row, &domain));
            let uninterned_eq = bin(BinaryOp::Eq, lit_text("gamma"), lit_text("alpha"));
            assert_solver_unknown(&eval_scalar(&uninterned_eq, &row, &domain));
        });
    }

    #[test]
    fn eval_predicate_filters_unknown_and_rejects_non_bool() {
        with_z3_config(&Config::new(), || {
            let domain = text_domain_with(&["alpha"]);
            let alpha_id = domain.id_for_literal("alpha").expect("alpha must be interned");
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    mk_col(None, "b_true", SqlType::Bool, SymVal::Bool(mk_bool(false, true))),
                    mk_col(None, "b_false", SqlType::Bool, SymVal::Bool(mk_bool(false, false))),
                    mk_col(None, "b_null_f", SqlType::Bool, SymVal::Bool(mk_bool(true, false))),
                    mk_col(None, "b_null_t", SqlType::Bool, SymVal::Bool(mk_bool(true, true))),
                    mk_col(None, "i_val", SqlType::Int, SymVal::Int(mk_int(false, 1))),
                    mk_col(None, "i_null", SqlType::Int, SymVal::Int(SymInt::null())),
                    mk_col(None, "t_val", SqlType::Text, SymVal::Text(mk_text(false, alpha_id))),
                ],
            };
            let cases = [
                (lit_bool(true), true),
                (col_expr(None, "b_true"), true),
                (bin(BinaryOp::Eq, lit_int(5), lit_int(5)), true),
                (lit_bool(false), false),
                (col_expr(None, "b_false"), false),
                (lit_null(), false),
                (bin(BinaryOp::Eq, lit_null(), lit_null()), false),
                (bin(BinaryOp::Neq, lit_null(), lit_int(5)), false),
                (col_expr(None, "b_null_f"), false),
                (col_expr(None, "b_null_t"), false),
            ];
            for (expr, expected) in cases {
                assert_predicate_eq(&expr, &row, &domain, expected);
            }
            let invalid = [
                lit_int(1),
                col_expr(None, "i_val"),
                col_expr(None, "i_null"),
                lit_text("alpha"),
                col_expr(None, "t_val"),
            ];
            for expr in invalid {
                assert_type_mismatch(&eval_predicate(&expr, &row, &domain));
            }
        });
    }

    #[test]
    fn is_null_and_is_not_null_are_always_two_valued() {
        with_z3_config(&Config::new(), || {
            let domain = text_domain_with(&["alpha"]);
            let alpha_id = domain.id_for_literal("alpha").expect("alpha must be interned");
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    mk_col(None, "i_val", SqlType::Int, SymVal::Int(mk_int(false, 42))),
                    mk_col(None, "i_null", SqlType::Int, SymVal::Int(mk_int(true, 42))),
                    mk_col(None, "b_val", SqlType::Bool, SymVal::Bool(mk_bool(false, false))),
                    mk_col(None, "b_null", SqlType::Bool, SymVal::Bool(mk_bool(true, true))),
                    mk_col(None, "t_val", SqlType::Text, SymVal::Text(mk_text(false, alpha_id))),
                    mk_col(None, "t_null", SqlType::Text, SymVal::Text(mk_text(true, alpha_id))),
                    mk_col(None, "t_null_ctor", SqlType::Text, SymVal::null_of_type(SqlType::Text)),
                ],
            };
            let cases = [
                (col_expr(None, "i_val"), false),
                (col_expr(None, "i_null"), true),
                (col_expr(None, "b_val"), false),
                (col_expr(None, "b_null"), true),
                (col_expr(None, "t_val"), false),
                (col_expr(None, "t_null"), true),
                (col_expr(None, "t_null_ctor"), true),
                (lit_int(0), false),
                (lit_bool(true), false),
                (lit_text("alpha"), false),
                (lit_null(), true),
            ];
            for (expr, expect_null) in cases {
                let is_null_exp = tri_from_bool(expect_null);
                let not_null_exp = tri_from_bool(!expect_null);
                assert_scalar_bool(&un(UnaryOp::IsNull, expr.clone()), &row, &domain, is_null_exp);
                assert_scalar_bool(&un(UnaryOp::IsNotNull, expr), &row, &domain, not_null_exp);
            }
            assert_predicate_eq(&un(UnaryOp::IsNull, lit_null()), &row, &domain, true);
            assert_predicate_eq(&un(UnaryOp::IsNotNull, lit_null()), &row, &domain, false);
        });
    }

    #[test]
    fn sym_is_not_distinct_from_null_cases() {
        with_z3_config(&Config::new(), || {
            let int_five = SymVal::Int(mk_int(false, 5));
            let int_null_first = SymVal::Int(mk_int(true, 5));
            let int_null_second = SymVal::Int(mk_int(true, 99));
            let bool_true = SymVal::Bool(mk_bool(false, true));
            let bool_null_first = SymVal::Bool(mk_bool(true, true));
            let bool_null_second = SymVal::Bool(mk_bool(true, false));
            let text_one = SymVal::Text(mk_text(false, 1));
            let text_null_first = SymVal::Text(mk_text(true, 1));
            let text_null_second = SymVal::Text(mk_text(true, 7));
            let untyped = SymVal::UntypedNull;

            assert_indf(&untyped, &untyped, true);
            assert_indf(&int_null_first, &int_null_second, true);
            assert_indf(&bool_null_first, &bool_null_second, true);
            assert_indf(&text_null_first, &text_null_second, true);
            assert_indf(&int_null_first, &untyped, true);
            assert_indf(&untyped, &int_null_first, true);
            assert_indf(&bool_null_first, &untyped, true);
            assert_indf(&untyped, &bool_null_first, true);
            assert_indf(&text_null_first, &untyped, true);
            assert_indf(&untyped, &text_null_first, true);

            assert_indf(&int_null_first, &int_five, false);
            assert_indf(&int_five, &int_null_first, false);
            assert_indf(&bool_null_first, &bool_true, false);
            assert_indf(&bool_true, &bool_null_first, false);
            assert_indf(&text_null_first, &text_one, false);
            assert_indf(&text_one, &text_null_first, false);
            assert_indf(&untyped, &int_five, false);
            assert_indf(&int_five, &untyped, false);
            assert_indf(&untyped, &bool_true, false);
            assert_indf(&bool_true, &untyped, false);
            assert_indf(&untyped, &text_one, false);
            assert_indf(&text_one, &untyped, false);
        });
    }

    #[test]
    fn sym_is_not_distinct_from_non_null_and_type_mismatches() {
        with_z3_config(&Config::new(), || {
            let int_seven = SymVal::Int(mk_int(false, 7));
            let int_eight = SymVal::Int(mk_int(false, 8));
            let bool_true = SymVal::Bool(mk_bool(false, true));
            let bool_false = SymVal::Bool(mk_bool(false, false));
            let text_first = SymVal::Text(mk_text(false, 3));
            let text_second = SymVal::Text(mk_text(false, 4));

            assert_indf(&int_seven, &int_seven, true);
            assert_indf(&int_seven, &int_eight, false);
            assert_indf(&bool_true, &bool_true, true);
            assert_indf(&bool_false, &bool_false, true);
            assert_indf(&bool_true, &bool_false, false);
            assert_indf(&bool_false, &bool_true, false);
            assert_indf(&text_first, &text_first, true);
            assert_indf(&text_first, &text_second, false);

            assert_indf_mismatch(&int_seven, &bool_true);
            assert_indf_mismatch(&bool_true, &int_seven);
            assert_indf_mismatch(&int_seven, &text_first);
            assert_indf_mismatch(&text_first, &int_seven);
            assert_indf_mismatch(&bool_true, &text_first);
            assert_indf_mismatch(&text_first, &bool_true);
        });
    }

    #[test]
    fn arithmetic_add_sub_neg_non_null_and_null_propagation() {
        with_z3_config(&Config::new(), || {
            let domain = empty_domain();
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![mk_col(None, "null_int", SqlType::Int, SymVal::Int(mk_int(true, 9)))],
            };
            let value_cases = [
                (bin(BinaryOp::Add, lit_int(3), lit_int(4)), Some(7)),
                (bin(BinaryOp::Add, lit_int(-5), lit_int(2)), Some(-3)),
                (bin(BinaryOp::Add, lit_int(0), lit_int(-7)), Some(-7)),
                (bin(BinaryOp::Sub, lit_int(10), lit_int(3)), Some(7)),
                (bin(BinaryOp::Sub, lit_int(3), lit_int(10)), Some(-7)),
                (bin(BinaryOp::Sub, lit_int(-4), lit_int(-9)), Some(5)),
                (un(UnaryOp::Neg, lit_int(0)), Some(0)),
                (un(UnaryOp::Neg, lit_int(7)), Some(-7)),
                (un(UnaryOp::Neg, lit_int(-7)), Some(7)),
                (un(UnaryOp::Neg, bin(BinaryOp::Sub, lit_int(3), lit_int(10))), Some(7)),
            ];
            for (expr, expected) in value_cases {
                assert_scalar_int(&expr, &row, &domain, expected);
            }
            let null_col = col_expr(None, "null_int");
            let null_cases = [
                bin(BinaryOp::Add, null_col.clone(), lit_int(1)),
                bin(BinaryOp::Add, lit_int(1), null_col.clone()),
                bin(BinaryOp::Add, null_col.clone(), null_col.clone()),
                bin(BinaryOp::Add, lit_null(), lit_int(1)),
                bin(BinaryOp::Add, lit_int(1), lit_null()),
                bin(BinaryOp::Add, lit_null(), lit_null()),
                bin(BinaryOp::Add, null_col.clone(), lit_null()),
                bin(BinaryOp::Sub, null_col.clone(), lit_int(1)),
                bin(BinaryOp::Sub, lit_int(1), null_col.clone()),
                bin(BinaryOp::Sub, null_col.clone(), null_col.clone()),
                bin(BinaryOp::Sub, lit_null(), lit_int(1)),
                bin(BinaryOp::Sub, lit_int(1), lit_null()),
                bin(BinaryOp::Sub, lit_null(), lit_null()),
                un(UnaryOp::Neg, null_col),
                un(UnaryOp::Neg, lit_null()),
            ];
            for expr in null_cases {
                assert_scalar_int(&expr, &row, &domain, None);
            }
        });
    }

    #[test]
    fn ordering_comparisons_boundaries_and_null_propagation() {
        with_z3_config(&Config::new(), || {
            let domain = empty_domain();
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![mk_col(None, "null_int", SqlType::Int, SymVal::Int(mk_int(true, 5)))],
            };
            let boundary_cases = [
                (bin(BinaryOp::Lt, lit_int(3), lit_int(5)), TriBool::True),
                (bin(BinaryOp::Lt, lit_int(5), lit_int(5)), TriBool::False),
                (bin(BinaryOp::Lt, lit_int(6), lit_int(5)), TriBool::False),
                (bin(BinaryOp::Lt, lit_int(-5), lit_int(-2)), TriBool::True),
                (bin(BinaryOp::Lte, lit_int(3), lit_int(5)), TriBool::True),
                (bin(BinaryOp::Lte, lit_int(5), lit_int(5)), TriBool::True),
                (bin(BinaryOp::Lte, lit_int(6), lit_int(5)), TriBool::False),
                (bin(BinaryOp::Lte, lit_int(-5), lit_int(-5)), TriBool::True),
                (bin(BinaryOp::Gt, lit_int(5), lit_int(3)), TriBool::True),
                (bin(BinaryOp::Gt, lit_int(5), lit_int(5)), TriBool::False),
                (bin(BinaryOp::Gt, lit_int(3), lit_int(5)), TriBool::False),
                (bin(BinaryOp::Gt, lit_int(-2), lit_int(-5)), TriBool::True),
                (bin(BinaryOp::Gte, lit_int(5), lit_int(3)), TriBool::True),
                (bin(BinaryOp::Gte, lit_int(5), lit_int(5)), TriBool::True),
                (bin(BinaryOp::Gte, lit_int(3), lit_int(5)), TriBool::False),
                (bin(BinaryOp::Gte, lit_int(-5), lit_int(-2)), TriBool::False),
            ];
            for (expr, expected) in boundary_cases {
                assert_scalar_bool(&expr, &row, &domain, expected);
            }
            for op in [BinaryOp::Lt, BinaryOp::Lte, BinaryOp::Gt, BinaryOp::Gte] {
                assert_ordering_null_propagation(op, &row, &domain);
            }
        });
    }

    #[test]
    fn scalar_operator_type_mismatches() {
        with_z3_config(&Config::new(), || {
            let domain = text_domain_with(&["x"]);
            let row = empty_row();
            let invalid = [
                bin(BinaryOp::Add, lit_int(1), lit_bool(true)),
                bin(BinaryOp::Add, lit_bool(true), lit_int(1)),
                bin(BinaryOp::Sub, lit_int(1), lit_text("x")),
                bin(BinaryOp::Add, lit_null(), lit_bool(true)),
                bin(BinaryOp::Sub, lit_bool(false), lit_null()),
                bin(BinaryOp::Lt, lit_null(), lit_text("x")),
                bin(BinaryOp::Lte, lit_text("x"), lit_null()),
                bin(BinaryOp::Gt, lit_int(1), lit_bool(true)),
                bin(BinaryOp::Gte, lit_bool(false), lit_int(1)),
                un(UnaryOp::Neg, lit_bool(true)),
                un(UnaryOp::Neg, lit_text("x")),
                un(UnaryOp::Not, lit_int(5)),
                un(UnaryOp::Not, lit_text("x")),
                bin(BinaryOp::And, lit_bool(true), lit_int(5)),
                bin(BinaryOp::And, lit_int(5), lit_bool(true)),
                bin(BinaryOp::And, lit_null(), lit_int(5)),
                bin(BinaryOp::Or, lit_bool(true), lit_text("x")),
                bin(BinaryOp::Or, lit_text("x"), lit_bool(false)),
                bin(BinaryOp::Or, lit_null(), lit_text("x")),
            ];
            for expr in invalid {
                assert_type_mismatch(&eval_scalar(&expr, &row, &domain));
            }
        });
    }

    #[test]
    fn column_resolution_and_unknown_column_propagation() {
        with_z3_config(&Config::new(), || {
            let domain = text_domain_with(&["hello"]);
            let hello_id = domain.id_for_literal("hello").expect("hello must be interned");
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    mk_col(Some("orders"), "amount", SqlType::Int, SymVal::Int(mk_int(false, 25))),
                    mk_col(
                        Some("orders"),
                        "paid",
                        SqlType::Bool,
                        SymVal::Bool(mk_bool(false, true)),
                    ),
                    mk_col(
                        Some("orders"),
                        "label",
                        SqlType::Text,
                        SymVal::Text(mk_text(false, hello_id)),
                    ),
                    mk_col(None, "flag", SqlType::Bool, SymVal::Bool(mk_bool(true, true))),
                ],
            };
            assert_scalar_int(&col_expr(Some("orders"), "amount"), &row, &domain, Some(25));
            assert_scalar_int(&col_expr(None, "amount"), &row, &domain, Some(25));
            assert_scalar_bool(&col_expr(Some("orders"), "paid"), &row, &domain, TriBool::True);
            assert_scalar_text(&col_expr(Some("orders"), "label"), &row, &domain, Some(hello_id));
            assert_scalar_bool(&col_expr(None, "flag"), &row, &domain, TriBool::Unknown);
            let null_val = eval_scalar(&lit_null(), &row, &domain).expect("literal null");
            match null_val {
                SymVal::UntypedNull => {}
                SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_) => {
                    panic!("expected UntypedNull, got {}", null_val.type_name());
                }
            }

            let missing_ref = ColumnRef::unqualified(ColumnName::new("missing"));
            let wrong_qual =
                ColumnRef::qualified(TableName::new("other"), ColumnName::new("amount"));
            let missing_expr = col_expr(None, "missing");
            let propagating = [
                missing_expr.clone(),
                un(UnaryOp::Neg, missing_expr.clone()),
                un(UnaryOp::IsNull, missing_expr.clone()),
                bin(BinaryOp::Add, missing_expr.clone(), lit_int(1)),
                bin(BinaryOp::Add, lit_int(1), missing_expr.clone()),
            ];
            for expr in propagating {
                assert_unknown_column(&eval_scalar(&expr, &row, &domain), &missing_ref);
            }
            assert_unknown_column(
                &eval_scalar(&col_expr(Some("other"), "amount"), &row, &domain),
                &wrong_qual,
            );
            assert_unknown_column(&eval_predicate(&missing_expr, &row, &domain), &missing_ref);
        });
    }

    #[test]
    fn symbolic_identities_hold_for_unconstrained_z3_variables() {
        with_z3_config(&Config::new(), || {
            let a = SymBool { is_null: Bool::new_const("a_null"), val: Bool::new_const("a_val") };
            let b = SymBool { is_null: Bool::new_const("b_null"), val: Bool::new_const("b_val") };
            let de_morgan_lhs = SymVal::Bool(kleene_not(&kleene_and(&a, &b)));
            let de_morgan_rhs = SymVal::Bool(kleene_or(&kleene_not(&a), &kleene_not(&b)));
            let de_morgan_equiv = sym_is_not_distinct_from(&de_morgan_lhs, &de_morgan_rhs)
                .expect("matching SymBool variants");
            let solver = Solver::new();
            solver.assert(de_morgan_equiv.not());
            assert_eq!(solver.check(), SatResult::Unsat);

            let x = SymInt { is_null: Bool::new_const("x_null"), val: Int::new_const("x_val") };
            let y = SymInt { is_null: Bool::new_const("y_null"), val: Int::new_const("y_val") };
            let x_val = SymVal::Int(x.clone());
            let reflexive = sym_is_not_distinct_from(&x_val, &x_val).expect("same SymInt");
            let ref_solver = Solver::new();
            ref_solver.assert(reflexive.not());
            assert_eq!(ref_solver.check(), SatResult::Unsat);

            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    mk_col(None, "x", SqlType::Int, SymVal::Int(x.clone())),
                    mk_col(None, "y", SqlType::Int, SymVal::Int(y.clone())),
                ],
            };
            let eq_pred = eval_predicate(
                &bin(BinaryOp::Eq, col_expr(None, "x"), col_expr(None, "y")),
                &row,
                &empty_domain(),
            )
            .expect("x = y predicate");
            let null_check = Solver::new();
            null_check.assert(&eq_pred);
            null_check.assert(Bool::or(&[&x.is_null, &y.is_null]));
            assert_eq!(null_check.check(), SatResult::Unsat);
        });
    }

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
