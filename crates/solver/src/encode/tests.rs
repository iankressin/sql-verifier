use std::collections::BTreeMap;

use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, Law, Literal, ProjectionItem, RelationalExpression,
    ScalarExpression, SqlType, TableName, TableSchema,
};
use z3::ast::Bool;
use z3::{Config, SatResult, Solver};

use crate::relational::encode_rel;
use crate::sym::{SymTable, SymVal};
use crate::test_support::{assert_invariant_err, col_meta, int_val, sym_row, sym_table};
use crate::text_domain::TextDomain;

use super::{alloc_input_tables, encode_axioms, encode_law_violation, keys_collide};

fn sample_catalog() -> Catalog {
    let mut tables = BTreeMap::new();
    tables.insert(
        TableName::new("parents"),
        TableSchema {
            columns: vec![ColumnDef {
                name: ColumnName::new("code"),
                ty: SqlType::Text,
                nullable: false,
            }],
        },
    );
    tables.insert(
        TableName::new("children"),
        TableSchema {
            columns: vec![
                ColumnDef { name: ColumnName::new("code"), ty: SqlType::Text, nullable: true },
                ColumnDef { name: ColumnName::new("flag"), ty: SqlType::Bool, nullable: false },
            ],
        },
    );
    Catalog { tables }
}

fn preserves_sum_law() -> Law {
    Law::PreservesSum {
        input_table: TableName::new("orders"),
        input_column: ColumnName::new("amount"),
        output_column: ColumnName::new("amount"),
    }
}

fn is_sat(formula: &Bool) -> bool {
    let solver = Solver::new();
    solver.assert(formula);
    solver.check() == SatResult::Sat
}

#[test]
fn alloc_input_tables_enforces_prefix_packed_symmetry_and_not_null() {
    z3::with_z3_config(&Config::new(), || {
        let catalog = sample_catalog();
        let (inputs, constraints) = alloc_input_tables(&catalog, 2);
        let parents = &inputs[&TableName::new("parents")];
        assert_eq!(parents.rows.len(), 2);

        let solver = Solver::new();
        for constraint in &constraints {
            solver.assert(constraint);
        }
        solver.assert(&parents.rows[1].present);
        solver.assert(parents.rows[0].present.not());
        assert_eq!(solver.check(), SatResult::Unsat);

        let null_solver = Solver::new();
        for constraint in &constraints {
            null_solver.assert(constraint);
        }
        null_solver.assert(&parents.rows[0].present);
        null_solver.assert(parents.rows[0].vals[0].is_null());
        assert_eq!(null_solver.check(), SatResult::Unsat);
    });
}

#[test]
fn encode_axioms_handles_text_foreign_key_and_empty_parent_table() {
    z3::with_z3_config(&Config::new(), || {
        let catalog = sample_catalog();
        let (mut inputs, _) = alloc_input_tables(&catalog, 1);
        let parent_schema = inputs[&TableName::new("parents")].schema.clone();
        inputs.insert(
            TableName::new("parents"),
            SymTable { schema: parent_schema, rows: Vec::new() },
        );
        let fk = Axiom::ForeignKey {
            child_table: TableName::new("children"),
            child_column: ColumnName::new("code"),
            parent_table: TableName::new("parents"),
            parent_column: ColumnName::new("code"),
        };
        let fk_constraints = encode_axioms(&[fk], &inputs).expect("FK encoding must succeed");

        let solver_non_null = Solver::new();
        for constraint in &fk_constraints {
            solver_non_null.assert(constraint);
        }
        let child_row = &inputs[&TableName::new("children")].rows[0];
        solver_non_null.assert(&child_row.present);
        solver_non_null.assert(child_row.vals[0].is_null().not());
        assert_eq!(solver_non_null.check(), SatResult::Unsat);

        let solver_null = Solver::new();
        for constraint in &fk_constraints {
            solver_null.assert(constraint);
        }
        solver_null.assert(&child_row.present);
        solver_null.assert(child_row.vals[0].is_null());
        assert_eq!(solver_null.check(), SatResult::Sat);
    });
}

#[test]
fn keys_collide_and_null_literal_projection_respect_nulls_distinct() {
    z3::with_z3_config(&Config::new(), || {
        let catalog = sample_catalog();
        let (inputs, _) = alloc_input_tables(&catalog, 2);
        let plan = RelationalExpression::Project {
            input: Box::new(RelationalExpression::Scan {
                table: TableName::new("parents"),
                alias: None,
            }),
            items: vec![ProjectionItem {
                expr: ScalarExpression::Literal(Literal::Null),
                alias: ColumnName::new("k"),
            }],
        };
        let domain = TextDomain::from_plan(&plan);
        let out = encode_rel(&plan, &inputs, &domain).expect("project must encode");
        assert_eq!(out.schema[0].ty, SqlType::Text);

        let not_distinct = keys_collide(&out.rows[0], &out.rows[1], &[0], false).expect("collide");
        let s1 = Solver::new();
        s1.assert(not_distinct.not());
        assert_eq!(s1.check(), SatResult::Unsat);

        let distinct = keys_collide(&out.rows[0], &out.rows[1], &[0], true).expect("collide");
        let s2 = Solver::new();
        s2.assert(&distinct);
        assert_eq!(s2.check(), SatResult::Unsat);
    });
}

#[test]
fn empty_tables_satisfy_not_null_unique_and_preserves_sum() {
    z3::with_z3_config(&Config::new(), || {
        let empty = sym_table(
            vec![col_meta(None, "id", SqlType::Int), col_meta(None, "amount", SqlType::Int)],
            Vec::new(),
        );
        let mut inputs = BTreeMap::new();
        inputs.insert(TableName::new("orders"), empty.clone());

        let not_null =
            encode_law_violation(&Law::NotNull { column: ColumnName::new("id") }, &inputs, &empty)
                .expect("NotNull must encode");
        assert!(!is_sat(&not_null));

        let unique = encode_law_violation(
            &Law::Unique { columns: vec![ColumnName::new("id")], nulls_distinct: false },
            &inputs,
            &empty,
        )
        .expect("Unique must encode");
        assert!(!is_sat(&unique));

        let preserves_sum = encode_law_violation(&preserves_sum_law(), &inputs, &empty)
            .expect("PreservesSum must encode");
        assert!(!is_sat(&preserves_sum));
    });
}

#[test]
fn preserves_sum_handles_nulls_and_detects_mismatches() {
    z3::with_z3_config(&Config::new(), || {
        let schema = vec![col_meta(None, "amount", SqlType::Int)];
        let inputs = BTreeMap::from([(
            TableName::new("orders"),
            sym_table(
                schema.clone(),
                vec![
                    sym_row(true, vec![int_val(Some(10))]),
                    sym_row(true, vec![int_val(None)]),
                    sym_row(false, vec![int_val(Some(99))]),
                ],
            ),
        )]);

        let matching_output = sym_table(
            schema.clone(),
            vec![sym_row(true, vec![int_val(Some(4))]), sym_row(true, vec![int_val(Some(6))])],
        );
        let ok_violation = encode_law_violation(&preserves_sum_law(), &inputs, &matching_output)
            .expect("matching PreservesSum must encode");
        assert!(!is_sat(&ok_violation));

        let all_null_input = BTreeMap::from([(
            TableName::new("orders"),
            sym_table(schema.clone(), vec![sym_row(true, vec![int_val(None)])]),
        )]);
        let empty_output = sym_table(schema.clone(), Vec::new());
        let null_vs_empty =
            encode_law_violation(&preserves_sum_law(), &all_null_input, &empty_output)
                .expect("all-null vs empty PreservesSum must encode");
        assert!(!is_sat(&null_vs_empty));

        let mismatched_output = sym_table(schema, vec![sym_row(true, vec![int_val(Some(9))])]);
        let bad_violation = encode_law_violation(&preserves_sum_law(), &inputs, &mismatched_output)
            .expect("mismatched PreservesSum must encode");
        assert!(is_sat(&bad_violation));
    });
}

#[test]
fn preserves_sum_rejects_unknown_table_and_non_int_column() {
    z3::with_z3_config(&Config::new(), || {
        let empty_inputs = BTreeMap::new();
        let empty_out = sym_table(vec![col_meta(None, "amount", SqlType::Int)], Vec::new());
        assert_invariant_err(&encode_law_violation(
            &preserves_sum_law(),
            &empty_inputs,
            &empty_out,
        ));

        let text_table = sym_table(
            vec![col_meta(None, "amount", SqlType::Text)],
            vec![sym_row(true, vec![SymVal::null_of_type(SqlType::Text)])],
        );
        let inputs = BTreeMap::from([(TableName::new("orders"), text_table)]);
        assert_invariant_err(&encode_law_violation(&preserves_sum_law(), &inputs, &empty_out));
    });
}
