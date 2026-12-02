use std::collections::BTreeMap;

use ir::{
    Catalog, CellValue, ColumnName, ColumnRef, Counterexample, OutputColumn, OutputSchema, Row,
    TableInstance, TableName, TableSchema,
};
use z3::Model;
use z3::ast::{Bool, Int};

use crate::error::SolverError;
use crate::sym::{SymCol, SymRow, SymTable, SymVal};
use crate::text_domain::TextDomain;

pub(crate) struct ExtractionContext<'a> {
    pub(crate) catalog: &'a Catalog,
    pub(crate) inputs: &'a BTreeMap<TableName, SymTable>,
    pub(crate) output: &'a SymTable,
    pub(crate) output_schema: &'a OutputSchema,
    pub(crate) text_domain: &'a TextDomain,
}

struct TextDecoder<'a> {
    domain: &'a TextDomain,
    extras: BTreeMap<i128, String>,
}

impl<'a> TextDecoder<'a> {
    fn new(domain: &'a TextDomain) -> Self {
        Self { domain, extras: BTreeMap::new() }
    }

    fn decode(&mut self, id: i128) -> String {
        self.domain.decode(id, &mut self.extras)
    }
}

pub(crate) fn extract_counterexample(
    model: &Model,
    ctx: &ExtractionContext<'_>,
) -> Result<Counterexample, SolverError> {
    let mut decoder = TextDecoder::new(ctx.text_domain);
    let mut inputs = BTreeMap::new();
    for (table_name, schema) in &ctx.catalog.tables {
        let sym_table = ctx
            .inputs
            .get(table_name)
            .ok_or_else(|| SolverError::UnknownTable(table_name.clone()))?;
        let instance = extract_input_table(model, table_name, schema, sym_table, &mut decoder)?;
        inputs.insert(table_name.clone(), instance);
    }
    let output = extract_output_table(model, ctx.output, ctx.output_schema, &mut decoder)?;
    Ok(Counterexample { inputs, output })
}

fn extract_input_table(
    model: &Model,
    table_name: &TableName,
    schema: &TableSchema,
    sym_table: &SymTable,
    decoder: &mut TextDecoder<'_>,
) -> Result<TableInstance, SolverError> {
    let columns: Vec<ColumnName> = schema.columns.iter().map(|col| col.name.clone()).collect();
    let mut rows = Vec::new();
    for (row_idx, sym_row) in sym_table.rows.iter().enumerate() {
        let present_sym = format!("{table_name}[{row_idx}].present");
        if !eval_bool(model, &sym_row.present, &present_sym)? {
            continue;
        }
        rows.push(extract_input_row(model, table_name, &columns, sym_row, decoder)?);
    }
    Ok(TableInstance { columns, rows })
}

fn extract_input_row(
    model: &Model,
    table_name: &TableName,
    columns: &[ColumnName],
    sym_row: &SymRow,
    decoder: &mut TextDecoder<'_>,
) -> Result<Row, SolverError> {
    let mut cells = BTreeMap::new();
    for col_name in columns {
        let col_ref = ColumnRef::qualified(table_name.clone(), col_name.clone());
        let sym_col = sym_row.resolve(&col_ref)?;
        let label = format!("{table_name}.{col_name}");
        let cell = eval_sym_val(model, &sym_col.val, &label, decoder)?;
        cells.insert(col_name.clone(), cell);
    }
    Ok(Row { cells })
}

fn extract_output_table(
    model: &Model,
    output: &SymTable,
    output_schema: &OutputSchema,
    decoder: &mut TextDecoder<'_>,
) -> Result<TableInstance, SolverError> {
    let columns: Vec<ColumnName> =
        output_schema.columns.iter().map(|col| col.name.clone()).collect();
    let mut rows = Vec::new();
    for (row_idx, sym_row) in output.rows.iter().enumerate() {
        let present_sym = format!("output[{row_idx}].present");
        if !eval_bool(model, &sym_row.present, &present_sym)? {
            continue;
        }
        rows.push(extract_output_row(model, sym_row, output_schema, decoder)?);
    }
    Ok(TableInstance { columns, rows })
}

fn extract_output_row(
    model: &Model,
    sym_row: &SymRow,
    output_schema: &OutputSchema,
    decoder: &mut TextDecoder<'_>,
) -> Result<Row, SolverError> {
    let mut cells = BTreeMap::new();
    for (idx, out_col) in output_schema.columns.iter().enumerate() {
        let resolved = resolve_output_col(sym_row, idx, out_col)?;
        let label = format!("output.{}", out_col.name);
        let cell = eval_sym_val(model, &resolved.val, &label, decoder)?;
        cells.insert(out_col.name.clone(), cell);
    }
    Ok(Row { cells })
}

fn resolve_output_col<'a>(
    sym_row: &'a SymRow,
    idx: usize,
    out_col: &OutputColumn,
) -> Result<&'a SymCol, SolverError> {
    if let Some(positional) = sym_row.cols.get(idx)
        && positional.name == out_col.name
        && positional.qualifier == out_col.qualifier
    {
        return Ok(positional);
    }
    let col_ref = ColumnRef { table: out_col.qualifier.clone(), column: out_col.name.clone() };
    sym_row.resolve(&col_ref)
}

fn eval_sym_val(
    model: &Model,
    val: &SymVal,
    symbol: &str,
    decoder: &mut TextDecoder<'_>,
) -> Result<CellValue, SolverError> {
    match val {
        SymVal::UntypedNull => Ok(CellValue::Null),
        SymVal::Int(sym_int) => {
            if eval_bool(model, &sym_int.is_null, symbol)? {
                return Ok(CellValue::Null);
            }
            Ok(CellValue::Int(eval_int(model, &sym_int.val, symbol)?))
        }
        SymVal::Bool(sym_bool) => {
            if eval_bool(model, &sym_bool.is_null, symbol)? {
                return Ok(CellValue::Null);
            }
            Ok(CellValue::Bool(eval_bool(model, &sym_bool.val, symbol)?))
        }
        SymVal::Text(sym_text) => {
            if eval_bool(model, &sym_text.is_null, symbol)? {
                return Ok(CellValue::Null);
            }
            let id = eval_int(model, &sym_text.val, symbol)?;
            Ok(CellValue::Text(decoder.decode(id)))
        }
    }
}

fn eval_bool(model: &Model, ast: &Bool, symbol: &str) -> Result<bool, SolverError> {
    model
        .eval(ast, true)
        .and_then(|evaluated| evaluated.as_bool())
        .ok_or_else(|| SolverError::ModelEvaluationFailed { symbol: symbol.to_owned() })
}

fn eval_int(model: &Model, ast: &Int, symbol: &str) -> Result<i128, SolverError> {
    let evaluated = model
        .eval(ast, true)
        .ok_or_else(|| SolverError::ModelEvaluationFailed { symbol: symbol.to_owned() })?;
    if let Some(value) = evaluated.as_i64() {
        return Ok(i128::from(value));
    }
    parse_smt_int(&evaluated.to_string())
}

fn parse_smt_int(raw: &str) -> Result<i128, SolverError> {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix("(- ").and_then(|rest| rest.strip_suffix(')')) {
        let digits = inner.trim();
        if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
            let signed = format!("-{digits}");
            if let Ok(value) = signed.parse::<i128>() {
                return Ok(value);
            }
        }
        return Err(SolverError::IntegerParseFailed { raw: raw.to_owned() });
    }
    let unsigned_part = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if !unsigned_part.is_empty()
        && unsigned_part.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(value) = trimmed.parse::<i128>()
    {
        return Ok(value);
    }
    Err(SolverError::IntegerParseFailed { raw: raw.to_owned() })
}

#[cfg(test)]
mod tests {
    use z3::ast::Int;
    use z3::{Config, SatResult, Solver};

    use crate::error::SolverError;

    use super::{eval_int, parse_smt_int};

    #[test]
    fn parse_smt_int_handles_positive_negative_and_i128_extremes() {
        assert_eq!(parse_smt_int("0"), Ok(0));
        assert_eq!(
            parse_smt_int("123456789012345678901234567890"),
            Ok(123_456_789_012_345_678_901_234_567_890)
        );
        assert_eq!(parse_smt_int("(- 42)"), Ok(-42));
        assert_eq!(
            parse_smt_int("(- 123456789012345678901234567890)"),
            Ok(-123_456_789_012_345_678_901_234_567_890)
        );
        assert_eq!(parse_smt_int("(- 170141183460469231731687303715884105728)"), Ok(i128::MIN));
        assert_eq!(parse_smt_int("170141183460469231731687303715884105727"), Ok(i128::MAX));
        assert_eq!(parse_smt_int("-99"), Ok(-99));
    }

    #[test]
    fn parse_smt_int_rejects_malformed_or_overflowing_inputs() {
        for bad in [
            "",
            "abc",
            "(- )",
            "(- -5)",
            "(-42)",
            "+5",
            "170141183460469231731687303715884105728",
            "(- 170141183460469231731687303715884105729)",
        ] {
            assert_eq!(
                parse_smt_int(bad),
                Err(SolverError::IntegerParseFailed { raw: bad.to_owned() })
            );
        }
    }

    #[test]
    fn eval_int_extracts_values_outside_i64_range_from_z3_model() {
        z3::with_z3_config(&Config::new(), || {
            let big_pos: i128 = i128::from(i64::MAX) + 1_000_000;
            let big_neg: i128 = i128::from(i64::MIN) - 1_000_000;
            let x = Int::new_const("x");
            let y = Int::new_const("y");
            let solver = Solver::new();
            solver.assert(x.eq(Int::from_i128(big_pos)));
            solver.assert(y.eq(Int::from_i128(big_neg)));
            assert_eq!(solver.check(), SatResult::Sat);
            let model = solver.get_model().expect("model must exist");
            assert_eq!(eval_int(&model, &x, "x"), Ok(big_pos));
            assert_eq!(eval_int(&model, &y, "y"), Ok(big_neg));
        });
    }
}
