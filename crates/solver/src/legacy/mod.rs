mod probes;

#[cfg(test)]
mod agreement_tests;
#[cfg(test)]
pub(crate) mod old_encoders;

use sqlws_ir::{
    Axiom, Claim, ClaimLabel, Law, LawName, LawResult, Outcome, Probe, RelationalExpression,
    TableName, VerificationOutcome,
};

use self::probes::{duplicate_keys, missing_parents, null_rows, scan, totals_differ};

pub(crate) fn law_claim(plan: &RelationalExpression, law: &Law) -> Claim {
    let subject = plan.clone();
    let (name, probe) = match law {
        Law::Unique { columns, nulls_distinct } => {
            (LawName::new("unique"), duplicate_keys(subject, columns, *nulls_distinct))
        }
        Law::NotNull { column } => (LawName::new("not_null"), null_rows(subject, column)),
        Law::PreservesSum { input_table, input_column, output_column } => (
            LawName::new("preserves_sum"),
            totals_differ(input_table, input_column, subject, output_column),
        ),
    };
    single_probe_claim(name, law.to_string(), None, probe)
}

pub(crate) fn axiom_claim(axiom: &Axiom) -> Claim {
    let (name, on, probe) = match axiom {
        Axiom::Unique { table, columns, nulls_distinct } => {
            (LawName::new("unique"), table, duplicate_keys(scan(table), columns, *nulls_distinct))
        }
        Axiom::NotNull { table, column } => {
            (LawName::new("not_null"), table, null_rows(scan(table), column))
        }
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => (
            LawName::new("foreign_key"),
            child_table,
            missing_parents(child_table, child_column, parent_table, parent_column),
        ),
    };
    single_probe_claim(name, axiom.to_string(), Some(on.clone()), probe)
}

pub(crate) fn law_result(law: &Law, outcome: Outcome) -> LawResult {
    let outcome = match outcome {
        Outcome::Proven { bound, uses: _ } => VerificationOutcome::ProvenUpToBound { bound },
        Outcome::Violated { counterexample, witness: _ } => {
            VerificationOutcome::Violated(counterexample)
        }
    };
    LawResult { law: law.clone(), outcome }
}

fn single_probe_claim(law: LawName, text: String, on: Option<TableName>, probe: Probe) -> Claim {
    let label = ClaimLabel { law, text, part_of: None, on };
    Claim { label, probes: vec![probe] }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sqlws_ir::{
        Axiom, Catalog, Claim, ClaimLabel, ColumnDef, ColumnName, Counterexample, Law, LawName,
        LawResult, Outcome, Piece, RelationalExpression, Row, SqlType, TableInstance, TableName,
        TableSchema, VerificationBound, VerificationOutcome, Witness, validate_claim,
    };

    use super::probes::{duplicate_keys, missing_parents, null_rows, scan, totals_differ};
    use super::{axiom_claim, law_claim, law_result};

    fn col(name: &str) -> ColumnName {
        ColumnName::new(name)
    }

    fn cols(names: &[&str]) -> Vec<ColumnName> {
        names.iter().copied().map(col).collect()
    }

    fn text(value: &str) -> Piece {
        Piece::Text(value.to_owned())
    }

    fn value(column: &str) -> Piece {
        Piece::Value(col(column))
    }

    fn count(column: &str) -> Piece {
        Piece::Count(col(column))
    }

    fn label(law: &str, text: &str, on: Option<TableName>) -> ClaimLabel {
        ClaimLabel { law: LawName::new(law), text: text.to_owned(), part_of: None, on }
    }

    fn orders() -> RelationalExpression {
        scan(&TableName::public("orders"))
    }

    fn single_probe_label(claim: Claim) -> ClaimLabel {
        assert_eq!(claim.probes.len(), 1, "{}", claim.label.text);
        claim.label
    }

    #[test]
    fn labels_match_display_text() {
        let preserves_sum = Law::PreservesSum {
            input_table: TableName::public("orders"),
            input_column: col("amount"),
            output_column: col("total_amount"),
        };
        assert_eq!(
            single_probe_label(law_claim(&orders(), &preserves_sum)),
            label("preserves_sum", "preserves_sum(public.orders.amount -> total_amount)", None),
        );
        let unique = Law::Unique { columns: cols(&["email"]), nulls_distinct: true };
        assert_eq!(
            single_probe_label(law_claim(&orders(), &unique)),
            label("unique", "unique(email, nulls_distinct = true)", None),
        );
        let users = TableName::public("users");
        let unique_users = Axiom::Unique {
            table: users.clone(),
            columns: cols(&["tenant_id", "email"]),
            nulls_distinct: false,
        };
        assert_eq!(
            single_probe_label(axiom_claim(&unique_users)),
            label("unique", "unique(public.users.tenant_id, public.users.email)", Some(users)),
        );
        let invoices = TableName::qualified("billing", "invoices");
        let foreign_key = Axiom::ForeignKey {
            child_table: invoices.clone(),
            child_column: col("order_id"),
            parent_table: TableName::public("orders"),
            parent_column: col("id"),
        };
        assert_eq!(
            single_probe_label(axiom_claim(&foreign_key)),
            label(
                "foreign_key",
                "foreign_key(billing.invoices.order_id -> public.orders.id)",
                Some(invoices),
            ),
        );
    }

    #[test]
    fn messages_use_the_fixed_wording() {
        assert_eq!(null_rows(orders(), &col("total")).says.0, [text("total is NULL")]);
        assert_eq!(
            duplicate_keys(orders(), &cols(&["id", "tenant_id"]), false).says.0,
            [
                text("key id = "),
                value("id"),
                text(", tenant_id = "),
                value("tenant_id"),
                text(" appears in "),
                count("dup_count"),
                text(" rows"),
            ]
        );
        assert_eq!(
            duplicate_keys(orders(), &[], true).says.0,
            [text("key appears in "), count("dup_count"), text(" rows")]
        );
        let orders_table = TableName::public("orders");
        assert_eq!(
            totals_differ(&orders_table, &col("amount"), orders(), &col("total_amount")).says.0,
            [
                text("output total_amount sums to "),
                count("output_total"),
                text(", public.orders.amount sums to "),
                count("input_total"),
            ]
        );
        let invoices = TableName::public("invoices");
        assert_eq!(
            missing_parents(&invoices, &col("order_id"), &orders_table, &col("id")).says.0,
            [text("order_id = "), value("child_key"), text(" has no match in public.orders.id"),]
        );
    }

    #[test]
    fn count_alias_avoids_key_names() {
        let table = TableName::public("t");
        let column = ColumnDef {
            name: col("dup_count"),
            ty: SqlType::Int,
            nullable: true,
            numeric_typmod: None,
        };
        let catalog = Catalog {
            tables: BTreeMap::from([(table.clone(), TableSchema { columns: vec![column] })]),
        };
        let probe = duplicate_keys(scan(&table), &cols(&["dup_count"]), false);
        assert_eq!(
            probe.says.0,
            [
                text("key dup_count = "),
                value("dup_count"),
                text(" appears in "),
                count("dup_count_"),
                text(" rows"),
            ]
        );
        let claim =
            Claim { label: label("unique", "unique(dup_count)", None), probes: vec![probe] };
        assert_eq!(validate_claim(&catalog, &claim), Ok(()));
        let twice = duplicate_keys(scan(&table), &cols(&["dup_count_", "dup_count"]), false);
        assert!(twice.says.0.contains(&count("dup_count__")));
    }

    #[test]
    fn law_result_keeps_the_law_and_drops_the_witness() {
        let law = Law::NotNull { column: col("total") };
        let proven = Outcome::Proven { bound: VerificationBound::MIN, uses: Vec::new() };
        assert_eq!(
            law_result(&law, proven),
            LawResult {
                law: law.clone(),
                outcome: VerificationOutcome::ProvenUpToBound { bound: VerificationBound::MIN },
            },
        );
        let cx = Counterexample { inputs: BTreeMap::new(), output: TableInstance::default() };
        let witness = Witness { probe: 0, row: Row::default() };
        let violated = Outcome::Violated { counterexample: cx.clone(), witness };
        assert_eq!(
            law_result(&law, violated),
            LawResult { law, outcome: VerificationOutcome::Violated(cx) },
        );
    }
}
