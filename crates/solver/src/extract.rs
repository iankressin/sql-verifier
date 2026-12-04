use std::collections::BTreeMap;

use sqlws_ir::{
    Catalog, CellValue, ColumnName, ColumnRef, Counterexample, OutputSchema, Row, TableInstance,
};
use z3::Model;
use z3::ast::{Bool, Int};

use crate::error::{Result, SolverError};
use crate::sym::{SymCol, SymInputs, SymRow, SymTable, SymVal, lookup_table};
use crate::text_domain::TextDomain;

pub(crate) struct Extractor<'a> {
    model: &'a Model,
    text_domain: &'a TextDomain,
    fresh_texts: BTreeMap<i128, String>,
}

impl<'a> Extractor<'a> {
    pub(crate) fn new(model: &'a Model, text_domain: &'a TextDomain) -> Self {
        Self { model, text_domain, fresh_texts: BTreeMap::new() }
    }

    pub(crate) fn counterexample(
        mut self,
        catalog: &Catalog,
        output_schema: &OutputSchema,
        inputs: &SymInputs,
        output: &SymTable,
    ) -> Result<Counterexample> {
        let mut input_instances = BTreeMap::new();
        for (table_name, schema) in &catalog.tables {
            let columns = schema.columns.iter().map(|col| col.name.clone()).collect();
            let sym_table = lookup_table(inputs, table_name)?;
            let instance = self.table(sym_table, table_name.as_ref(), columns)?;
            input_instances.insert(table_name.clone(), instance);
        }
        let output_columns = output_schema.columns.iter().map(|col| col.name.clone());
        let output = self.table(output, "output", output_columns.collect())?;
        Ok(Counterexample { inputs: input_instances, output })
    }

    fn table(
        &mut self,
        sym_table: &SymTable,
        label: &str,
        columns: Vec<ColumnName>,
    ) -> Result<TableInstance> {
        let mut rows = Vec::new();
        for (row_idx, sym_row) in sym_table.rows.iter().enumerate() {
            if !eval_bool(self.model, &sym_row.present, &format!("{label}[{row_idx}].present"))? {
                continue;
            }
            let mut cells = Vec::with_capacity(columns.len());
            for (col_idx, name) in columns.iter().enumerate() {
                let sym_col = schema_column(sym_row, col_idx, name)?;
                cells.push(self.cell(&sym_col.val, &format!("{label}.{name}"))?);
            }
            rows.push(Row { cells });
        }
        Ok(TableInstance { columns, rows })
    }

    fn cell(&mut self, val: &SymVal, symbol: &str) -> Result<CellValue> {
        if eval_bool(self.model, &val.is_null_bool(), symbol)? {
            return Ok(CellValue::Null);
        }
        Ok(match val {
            SymVal::Int(sym_int) => CellValue::Int(eval_int(self.model, &sym_int.val, symbol)?),
            SymVal::Bool(sym_bool) => {
                CellValue::Bool(eval_bool(self.model, &sym_bool.val, symbol)?)
            }
            SymVal::Text(sym_text) => {
                let id = eval_int(self.model, &sym_text.val, symbol)?;
                CellValue::Text(self.text_domain.decode(id, &mut self.fresh_texts))
            }
            SymVal::UntypedNull => CellValue::Null,
        })
    }
}

fn schema_column<'r>(sym_row: &'r SymRow, col_idx: usize, name: &ColumnName) -> Result<&'r SymCol> {
    sym_row
        .cols
        .get(col_idx)
        .filter(|sym_col| sym_col.name == *name)
        .ok_or_else(|| SolverError::UnknownColumn(ColumnRef::unqualified(name.clone())))
}

fn eval_bool(model: &Model, ast: &Bool, symbol: &str) -> Result<bool> {
    model
        .eval(ast, true)
        .and_then(|evaluated| evaluated.as_bool())
        .ok_or_else(|| SolverError::ModelEvaluationFailed { symbol: symbol.to_owned() })
}

fn eval_int(model: &Model, ast: &Int, symbol: &str) -> Result<i128> {
    let evaluated = model
        .eval(ast, true)
        .ok_or_else(|| SolverError::ModelEvaluationFailed { symbol: symbol.to_owned() })?;
    parse_smt_int(&evaluated.to_string())
}

fn parse_smt_int(raw: &str) -> Result<i128> {
    let parse_failed = || SolverError::IntegerParseFailed { raw: raw.to_owned() };
    let trimmed = raw.trim();
    let signed = match trimmed.strip_prefix("(- ").and_then(|rest| rest.strip_suffix(')')) {
        Some(magnitude) => format!("-{}", magnitude.trim()),
        None => trimmed.to_owned(),
    };
    let digits = signed.strip_prefix('-').unwrap_or(&signed);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(parse_failed());
    }
    signed.parse().map_err(|_| parse_failed())
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{CellValue, ColumnName, ColumnRef, RelationalExpression, SqlType, TableName};
    use z3::ast::{Bool, Int};
    use z3::{Config, SatResult, Solver};

    use crate::error::SolverError;
    use crate::sym::{SymCol, SymInt, SymRow, SymTable, SymVal};
    use crate::text_domain::TextDomain;

    use super::{Extractor, eval_int, parse_smt_int};

    #[test]
    fn table_rejects_rows_that_disagree_with_schema_columns() {
        z3::with_z3_config(&Config::new(), || {
            let solver = Solver::new();
            assert_eq!(solver.check(), SatResult::Sat);
            let model = solver.get_model().expect("empty solver must produce a model");
            let plan = RelationalExpression::Scan { table: TableName::new("t"), alias: None };
            let text_domain = TextDomain::from_plan(&plan);
            let mut extractor = Extractor::new(&model, &text_domain);
            let table = SymTable {
                rows: vec![SymRow {
                    present: Bool::from_bool(true),
                    cols: vec![SymCol {
                        qualifier: Some(TableName::new("t")),
                        name: ColumnName::new("a"),
                        ty: SqlType::Int,
                        val: SymVal::null_of_type(SqlType::Int),
                    }],
                }],
            };

            let missing =
                extractor.table(&table, "t", vec![ColumnName::new("a"), ColumnName::new("b")]);
            assert_eq!(
                missing.err(),
                Some(SolverError::UnknownColumn(ColumnRef::unqualified(ColumnName::new("b"))))
            );

            let renamed = extractor.table(&table, "t", vec![ColumnName::new("z")]);
            assert_eq!(
                renamed.err(),
                Some(SolverError::UnknownColumn(ColumnRef::unqualified(ColumnName::new("z"))))
            );

            let matching = extractor
                .table(&table, "t", vec![ColumnName::new("a")])
                .expect("schema-aligned row must extract");
            assert_eq!(matching.rows.len(), 1);
            assert_eq!(matching.rows[0].cells, vec![CellValue::Null]);
        });
    }

    #[test]
    fn table_preserves_duplicate_column_names_positionally() {
        z3::with_z3_config(&Config::new(), || {
            let solver = Solver::new();
            assert_eq!(solver.check(), SatResult::Sat);
            let model = solver.get_model().expect("empty solver must produce a model");
            let plan = RelationalExpression::Scan { table: TableName::new("orders"), alias: None };
            let text_domain = TextDomain::from_plan(&plan);
            let mut extractor = Extractor::new(&model, &text_domain);
            let table = SymTable {
                rows: vec![SymRow {
                    present: Bool::from_bool(true),
                    cols: vec![
                        SymCol {
                            qualifier: Some(TableName::new("orders")),
                            name: ColumnName::new("id"),
                            ty: SqlType::Int,
                            val: SymVal::Int(SymInt::non_null(Int::from_i64(10))),
                        },
                        SymCol {
                            qualifier: Some(TableName::new("customers")),
                            name: ColumnName::new("id"),
                            ty: SqlType::Int,
                            val: SymVal::Int(SymInt::non_null(Int::from_i64(20))),
                        },
                    ],
                }],
            };

            let columns = vec![ColumnName::new("id"), ColumnName::new("id")];
            let extracted = extractor
                .table(&table, "output", columns.clone())
                .expect("join output with duplicate column names must extract");
            assert_eq!(extracted.columns, columns);
            assert_eq!(extracted.rows.len(), 1);
            assert_eq!(extracted.rows[0].cells, vec![CellValue::Int(10), CellValue::Int(20)]);
        });
    }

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
