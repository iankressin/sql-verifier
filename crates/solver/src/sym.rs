use std::collections::BTreeMap;

use sqlws_ir::{ColumnName, ColumnRef, SqlType, TableName};
use z3::ast::{Ast, Bool, Dynamic, Int};

use crate::error::{Result, SolverError};

#[derive(Clone, Debug)]
pub(crate) struct Nullable<T> {
    pub(crate) is_null: Bool,
    pub(crate) val: T,
}

pub(crate) type SymInt = Nullable<Int>;
pub(crate) type SymBool = Nullable<Bool>;

#[derive(Clone, Debug)]
pub(crate) struct SymText {
    pub(crate) is_null: Bool,
    pub(crate) val: Int,
}

impl<T> Nullable<T> {
    pub(crate) fn non_null(val: T) -> Self {
        Self { is_null: Bool::from_bool(false), val }
    }
}

impl<T: Ast> Nullable<T> {
    fn erased(&self) -> Nullable<Dynamic> {
        Nullable { is_null: self.is_null.clone(), val: Dynamic::from_ast(&self.val) }
    }
}

impl SymInt {
    pub(crate) fn null() -> Self {
        Self { is_null: Bool::from_bool(true), val: Int::from_i64(0) }
    }
}

impl SymBool {
    pub(crate) fn null() -> Self {
        Self { is_null: Bool::from_bool(true), val: Bool::from_bool(false) }
    }
}

impl SymText {
    pub(crate) fn null() -> Self {
        Self { is_null: Bool::from_bool(true), val: Int::from_i64(0) }
    }

    pub(crate) fn non_null(id: Int) -> Self {
        Self { is_null: Bool::from_bool(false), val: id }
    }

    fn erased(&self) -> Nullable<Dynamic> {
        Nullable { is_null: self.is_null.clone(), val: Dynamic::from_ast(&self.val) }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum SymVal {
    Int(SymInt),
    Bool(SymBool),
    Text(SymText),
    // SQL: a bare NULL literal has no type of its own and coerces to a NULL of any type.
    UntypedNull,
}

impl SymVal {
    pub(crate) fn null_of_type(ty: SqlType) -> Self {
        match ty {
            SqlType::Int => Self::Int(SymInt::null()),
            SqlType::Bool => Self::Bool(SymBool::null()),
            SqlType::Text => Self::Text(SymText::null()),
        }
    }

    pub(crate) fn is_null_bool(&self) -> Bool {
        match self {
            Self::Int(sym_int) => sym_int.is_null.clone(),
            Self::Bool(sym_bool) => sym_bool.is_null.clone(),
            Self::Text(sym_text) => sym_text.is_null.clone(),
            Self::UntypedNull => Bool::from_bool(true),
        }
    }

    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            Self::Int(_) => "INT",
            Self::Bool(_) => "BOOL",
            Self::Text(_) => "TEXT",
            Self::UntypedNull => "NULL",
        }
    }

    pub(crate) fn into_int(self) -> Result<Option<SymInt>> {
        match self {
            Self::Int(sym_int) => Ok(Some(sym_int)),
            Self::UntypedNull => Ok(None),
            Self::Bool(_) | Self::Text(_) => {
                Err(SolverError::type_mismatch("INT", self.type_name()))
            }
        }
    }

    pub(crate) fn into_bool(self) -> Result<Option<SymBool>> {
        match self {
            Self::Bool(sym_bool) => Ok(Some(sym_bool)),
            Self::UntypedNull => Ok(None),
            Self::Int(_) | Self::Text(_) => {
                Err(SolverError::type_mismatch("BOOL", self.type_name()))
            }
        }
    }

    pub(crate) fn typed_pair(&self, other: &Self) -> Result<Option<[Nullable<Dynamic>; 2]>> {
        match (self, other) {
            (Self::Int(left), Self::Int(right)) => Ok(Some([left.erased(), right.erased()])),
            (Self::Bool(left), Self::Bool(right)) => Ok(Some([left.erased(), right.erased()])),
            (Self::Text(left), Self::Text(right)) => Ok(Some([left.erased(), right.erased()])),
            (
                Self::UntypedNull,
                Self::UntypedNull | Self::Int(_) | Self::Bool(_) | Self::Text(_),
            )
            | (Self::Int(_) | Self::Bool(_) | Self::Text(_), Self::UntypedNull) => Ok(None),
            (Self::Int(_), Self::Bool(_) | Self::Text(_))
            | (Self::Bool(_), Self::Int(_) | Self::Text(_))
            | (Self::Text(_), Self::Int(_) | Self::Bool(_)) => {
                Err(SolverError::type_mismatch(self.type_name(), other.type_name()))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SymCol {
    pub(crate) qualifier: Option<TableName>,
    pub(crate) name: ColumnName,
    pub(crate) ty: SqlType,
    pub(crate) val: SymVal,
}

#[derive(Clone, Debug)]
pub(crate) struct SymRow {
    pub(crate) present: Bool,
    pub(crate) cols: Vec<SymCol>,
}

impl SymRow {
    pub(crate) fn resolve(&self, col_ref: &ColumnRef) -> Result<&SymCol> {
        let mut matches = self.cols.iter().filter(|col| match &col_ref.table {
            Some(table) => col.qualifier.as_ref() == Some(table) && col.name == col_ref.column,
            None => col.name == col_ref.column,
        });
        let Some(first) = matches.next() else {
            return Err(SolverError::UnknownColumn(col_ref.clone()));
        };
        if matches.next().is_some() {
            return Err(SolverError::AmbiguousColumn(col_ref.column.clone()));
        }
        Ok(first)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SymTable {
    pub(crate) rows: Vec<SymRow>,
}

impl SymTable {
    pub(crate) fn row_pairs(&self) -> impl Iterator<Item = (&SymRow, &SymRow)> {
        let rows = &self.rows;
        rows.iter().enumerate().flat_map(move |(i, a)| rows.iter().skip(i + 1).map(move |b| (a, b)))
    }
}

impl FromIterator<SymRow> for SymTable {
    fn from_iter<I: IntoIterator<Item = SymRow>>(rows: I) -> Self {
        Self { rows: rows.into_iter().collect() }
    }
}

pub(crate) type SymInputs = BTreeMap<TableName, SymTable>;

pub(crate) fn lookup_table<'a>(inputs: &'a SymInputs, table: &TableName) -> Result<&'a SymTable> {
    inputs.get(table).ok_or_else(|| SolverError::UnknownTable(table.clone()))
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{ColumnName, ColumnRef, SqlType, TableName};
    use z3::ast::{Bool, Int};
    use z3::{Config, Model, SatResult, Solver};

    use super::{SymBool, SymCol, SymInt, SymRow, SymTable, SymText, SymVal};
    use crate::error::SolverError;

    fn sat_model() -> Model {
        let solver = Solver::new();
        assert_eq!(solver.check(), SatResult::Sat);
        solver.get_model().expect("empty solver must produce a model")
    }

    fn eval_bool(model: &Model, expr: &Bool) -> bool {
        model
            .eval(expr, true)
            .and_then(|value| value.as_bool())
            .expect("model must evaluate Bool to concrete boolean")
    }

    fn eval_i64(model: &Model, expr: &Int) -> i64 {
        model
            .eval(expr, true)
            .and_then(|value| value.as_i64())
            .expect("model must evaluate Int to concrete i64")
    }

    fn col(qualifier: Option<&str>, name: &str, ty: SqlType) -> SymCol {
        SymCol {
            qualifier: qualifier.map(TableName::new),
            name: ColumnName::new(name),
            ty,
            val: SymVal::null_of_type(ty),
        }
    }

    fn assert_null_of_type(model: &Model, ty: SqlType) {
        match SymVal::null_of_type(ty) {
            SymVal::Int(sym) => {
                assert_eq!(ty, SqlType::Int);
                assert!(eval_bool(model, &sym.is_null));
                assert_eq!(eval_i64(model, &sym.val), 0);
            }
            SymVal::Bool(sym) => {
                assert_eq!(ty, SqlType::Bool);
                assert!(eval_bool(model, &sym.is_null));
                assert!(!eval_bool(model, &sym.val));
            }
            SymVal::Text(sym) => {
                assert_eq!(ty, SqlType::Text);
                assert!(eval_bool(model, &sym.is_null));
                assert_eq!(eval_i64(model, &sym.val), 0);
            }
            SymVal::UntypedNull => panic!("null_of_type({ty:?}) returned UntypedNull"),
        }
    }

    #[test]
    fn null_of_type_encodes_typed_nulls_with_dummy_values() {
        z3::with_z3_config(&Config::new(), || {
            let model = sat_model();
            assert_null_of_type(&model, SqlType::Int);
            assert_null_of_type(&model, SqlType::Bool);
            assert_null_of_type(&model, SqlType::Text);
        });
    }

    #[test]
    fn is_null_bool_and_type_name_cover_all_variants() {
        z3::with_z3_config(&Config::new(), || {
            let model = sat_model();

            let non_null_int =
                SymVal::Int(SymInt { is_null: Bool::from_bool(false), val: Int::from_i64(42) });
            let non_null_bool = SymVal::Bool(SymBool {
                is_null: Bool::from_bool(false),
                val: Bool::from_bool(true),
            });
            let non_null_text =
                SymVal::Text(SymText { is_null: Bool::from_bool(false), val: Int::from_i64(7) });
            let untyped_null = SymVal::UntypedNull;

            assert!(!eval_bool(&model, &non_null_int.is_null_bool()));
            assert!(!eval_bool(&model, &non_null_bool.is_null_bool()));
            assert!(!eval_bool(&model, &non_null_text.is_null_bool()));
            assert!(eval_bool(&model, &untyped_null.is_null_bool()));

            assert!(eval_bool(&model, &SymVal::null_of_type(SqlType::Int).is_null_bool()));
            assert!(eval_bool(&model, &SymVal::null_of_type(SqlType::Bool).is_null_bool()));
            assert!(eval_bool(&model, &SymVal::null_of_type(SqlType::Text).is_null_bool()));

            assert_eq!(non_null_int.type_name(), "INT");
            assert_eq!(non_null_bool.type_name(), "BOOL");
            assert_eq!(non_null_text.type_name(), "TEXT");
            assert_eq!(untyped_null.type_name(), "NULL");
        });
    }

    #[test]
    fn resolve_hits_qualified_and_unqualified_columns() {
        z3::with_z3_config(&Config::new(), || {
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    col(Some("users"), "id", SqlType::Int),
                    col(Some("orders"), "id", SqlType::Text),
                    col(Some("users"), "active", SqlType::Bool),
                    col(None, "total", SqlType::Int),
                ],
            };

            let users_id = row
                .resolve(&ColumnRef::qualified(TableName::new("users"), ColumnName::new("id")))
                .expect("users.id should resolve");
            assert_eq!(users_id.qualifier, Some(TableName::new("users")));
            assert_eq!(users_id.name, ColumnName::new("id"));
            assert_eq!(users_id.ty, SqlType::Int);
            assert_eq!(users_id.val.type_name(), "INT");

            let orders_id = row
                .resolve(&ColumnRef::qualified(TableName::new("orders"), ColumnName::new("id")))
                .expect("orders.id should resolve");
            assert_eq!(orders_id.qualifier, Some(TableName::new("orders")));
            assert_eq!(orders_id.name, ColumnName::new("id"));
            assert_eq!(orders_id.ty, SqlType::Text);
            assert_eq!(orders_id.val.type_name(), "TEXT");

            let active = row
                .resolve(&ColumnRef::unqualified(ColumnName::new("active")))
                .expect("unique qualified column should resolve unqualified");
            assert_eq!(active.qualifier, Some(TableName::new("users")));
            assert_eq!(active.ty, SqlType::Bool);

            let total = row
                .resolve(&ColumnRef::unqualified(ColumnName::new("total")))
                .expect("unqualified column should resolve unqualified");
            assert_eq!(total.qualifier, None);
            assert_eq!(total.ty, SqlType::Int);
        });
    }

    #[test]
    fn resolve_reports_unknown_columns() {
        z3::with_z3_config(&Config::new(), || {
            let row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    col(Some("users"), "id", SqlType::Int),
                    col(None, "total", SqlType::Int),
                ],
            };

            let wrong_table = ColumnRef::qualified(TableName::new("orders"), ColumnName::new("id"));
            assert_eq!(
                row.resolve(&wrong_table).err(),
                Some(SolverError::UnknownColumn(wrong_table))
            );

            let qualified_for_unqualified =
                ColumnRef::qualified(TableName::new("users"), ColumnName::new("total"));
            assert_eq!(
                row.resolve(&qualified_for_unqualified).err(),
                Some(SolverError::UnknownColumn(qualified_for_unqualified))
            );

            let missing_unqualified = ColumnRef::unqualified(ColumnName::new("missing"));
            assert_eq!(
                row.resolve(&missing_unqualified).err(),
                Some(SolverError::UnknownColumn(missing_unqualified))
            );
        });
    }

    #[test]
    fn resolve_reports_unqualified_and_qualified_ambiguity() {
        z3::with_z3_config(&Config::new(), || {
            let unqualified_dup_row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    col(Some("users"), "id", SqlType::Int),
                    col(Some("orders"), "id", SqlType::Int),
                ],
            };
            let unqualified_ref = ColumnRef::unqualified(ColumnName::new("id"));
            assert_eq!(
                unqualified_dup_row.resolve(&unqualified_ref).err(),
                Some(SolverError::AmbiguousColumn(ColumnName::new("id")))
            );

            let qualified_dup_row = SymRow {
                present: Bool::from_bool(true),
                cols: vec![
                    col(Some("users"), "id", SqlType::Int),
                    col(Some("users"), "id", SqlType::Text),
                ],
            };
            let qualified_ref =
                ColumnRef::qualified(TableName::new("users"), ColumnName::new("id"));
            assert_eq!(
                qualified_dup_row.resolve(&qualified_ref).err(),
                Some(SolverError::AmbiguousColumn(ColumnName::new("id")))
            );
        });
    }

    #[test]
    fn sym_table_preserves_rows_presence_and_column_metadata() {
        z3::with_z3_config(&Config::new(), || {
            let model = sat_model();
            let table = SymTable {
                rows: vec![
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![col(Some("users"), "id", SqlType::Int)],
                    },
                    SymRow {
                        present: Bool::from_bool(false),
                        cols: vec![col(Some("users"), "id", SqlType::Int)],
                    },
                ],
            };

            let cloned = table.clone();
            assert_eq!(table.rows.len(), 2);
            assert_eq!(cloned.rows.len(), table.rows.len());
            assert!(eval_bool(&model, &table.rows[0].present));
            assert!(!eval_bool(&model, &table.rows[1].present));

            let first_col = cloned.rows[0]
                .resolve(&ColumnRef::qualified(TableName::new("users"), ColumnName::new("id")))
                .expect("first row should contain users.id");
            assert_eq!(first_col.ty, SqlType::Int);
            assert!(eval_bool(&model, &first_col.val.is_null_bool()));
        });
    }
}
