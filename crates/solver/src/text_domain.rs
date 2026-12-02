use std::collections::{BTreeMap, BTreeSet};

use ir::{Literal, RelationalExpression, ScalarExpression};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TextDomain {
    literals: Vec<String>,
    by_text: BTreeMap<String, i64>,
}

impl TextDomain {
    #[must_use]
    pub(crate) fn from_plan(plan: &RelationalExpression) -> Self {
        let mut collected = BTreeSet::new();
        collect_plan_literals(plan, &mut collected);

        let mut literals = Vec::with_capacity(collected.len());
        let mut by_text = BTreeMap::new();
        let mut next_id: i64 = 0;
        for text in collected {
            by_text.insert(text.clone(), next_id);
            literals.push(text);
            next_id = next_id.saturating_add(1);
        }

        Self { literals, by_text }
    }

    #[must_use]
    pub(crate) fn id_for_literal(&self, text: &str) -> Option<i64> {
        self.by_text.get(text).copied()
    }

    pub(crate) fn decode(&self, id: i128, extras: &mut BTreeMap<i128, String>) -> String {
        if let Some(known) = usize::try_from(id).ok().and_then(|idx| self.literals.get(idx)) {
            return known.clone();
        }
        if let Some(existing) = extras.get(&id) {
            return existing.clone();
        }
        let fresh = self.next_fresh_name(extras);
        extras.insert(id, fresh.clone());
        fresh
    }

    fn next_fresh_name(&self, extras: &BTreeMap<i128, String>) -> String {
        let mut counter: u64 = 0;
        loop {
            let candidate = format!("s{counter}");
            let used_by_literal = self.by_text.contains_key(&candidate);
            let used_by_extra = extras.values().any(|existing| *existing == candidate);
            if !used_by_literal && !used_by_extra {
                return candidate;
            }
            counter = counter.saturating_add(1);
        }
    }
}

fn collect_plan_literals(plan: &RelationalExpression, out: &mut BTreeSet<String>) {
    match plan {
        RelationalExpression::Scan { .. } => {}
        RelationalExpression::Filter { input, predicate } => {
            collect_plan_literals(input, out);
            collect_expr_literals(predicate, out);
        }
        RelationalExpression::Project { input, items } => {
            collect_plan_literals(input, out);
            for item in items {
                collect_expr_literals(&item.expr, out);
            }
        }
        RelationalExpression::Join { left, right, on, .. } => {
            collect_plan_literals(left, out);
            collect_plan_literals(right, out);
            collect_expr_literals(on, out);
        }
        RelationalExpression::Aggregate { input, .. }
        | RelationalExpression::Distinct { input } => collect_plan_literals(input, out),
    }
}

fn collect_expr_literals(scalar: &ScalarExpression, out: &mut BTreeSet<String>) {
    match scalar {
        ScalarExpression::Column(_) => {}
        ScalarExpression::Literal(literal) => collect_literal(literal, out),
        ScalarExpression::Unary { expr, .. } => collect_expr_literals(expr, out),
        ScalarExpression::Binary { left, right, .. } => {
            collect_expr_literals(left, out);
            collect_expr_literals(right, out);
        }
    }
}

fn collect_literal(literal: &Literal, out: &mut BTreeSet<String>) {
    match literal {
        Literal::Null | Literal::Int(_) | Literal::Bool(_) => {}
        Literal::Text(text) => {
            out.insert(text.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ir::{
        AggOp, AggregateExpression, BinaryOp, ColumnName, ColumnRef, JoinKind, Literal,
        ProjectionItem, RelationalExpression, ScalarExpression, TableName, UnaryOp,
    };

    use super::TextDomain;

    fn scan(table: &str) -> RelationalExpression {
        RelationalExpression::Scan { table: TableName::new(table), alias: None }
    }

    fn col(name: &str) -> ScalarExpression {
        ScalarExpression::Column(ColumnRef::unqualified(ColumnName::new(name)))
    }

    fn text(value: &str) -> ScalarExpression {
        ScalarExpression::Literal(Literal::Text(String::from(value)))
    }

    fn binary(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
        ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
    }

    fn build_composite_plan() -> RelationalExpression {
        let non_text_pred = binary(
            BinaryOp::And,
            binary(BinaryOp::Eq, col("count"), ScalarExpression::Literal(Literal::Int(7))),
            binary(
                BinaryOp::Or,
                binary(BinaryOp::Eq, col("flag"), ScalarExpression::Literal(Literal::Bool(true))),
                binary(BinaryOp::Eq, col("note"), ScalarExpression::Literal(Literal::Null)),
            ),
        );
        let or_text = binary(
            BinaryOp::Or,
            binary(BinaryOp::Eq, col("status"), text("zebra")),
            binary(BinaryOp::Eq, col("kind"), text("alpha")),
        );
        let text_pred = ScalarExpression::Unary { op: UnaryOp::Not, expr: Box::new(or_text) };
        let filtered_left = RelationalExpression::Filter {
            input: Box::new(scan("orders")),
            predicate: binary(BinaryOp::And, non_text_pred, text_pred),
        };
        let join_on = binary(
            BinaryOp::And,
            binary(BinaryOp::Eq, col("region"), text("mango")),
            binary(BinaryOp::Neq, col("kind"), text("alpha")),
        );
        let filtered_right = RelationalExpression::Filter {
            input: Box::new(scan("customers")),
            predicate: binary(BinaryOp::Eq, col("tier"), text("delta")),
        };
        let joined = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(filtered_left),
            right: Box::new(filtered_right),
            on: join_on,
        };
        let count_all = AggregateExpression { op: AggOp::CountStar, alias: ColumnName::new("n") };
        let aggregated = RelationalExpression::Aggregate {
            input: Box::new(joined),
            group_by: vec![ColumnRef::unqualified(ColumnName::new("status"))],
            aggregates: vec![count_all],
        };
        let projected = RelationalExpression::Project {
            input: Box::new(aggregated),
            items: vec![
                ProjectionItem { expr: text("beta"), alias: ColumnName::new("tag") },
                ProjectionItem { expr: text("zebra"), alias: ColumnName::new("dup") },
            ],
        };
        RelationalExpression::Distinct { input: Box::new(projected) }
    }

    #[test]
    fn assigns_deterministic_sorted_ids_across_all_plan_nodes_and_round_trips() {
        let plan = build_composite_plan();
        let domain = TextDomain::from_plan(&plan);
        assert_eq!(domain, TextDomain::from_plan(&plan));

        let expected = [("alpha", 0_i64), ("beta", 1), ("delta", 2), ("mango", 3), ("zebra", 4)];
        let mut extras = BTreeMap::new();
        for (literal, expected_id) in expected {
            assert_eq!(domain.id_for_literal(literal), Some(expected_id));
            assert_eq!(domain.decode(i128::from(expected_id), &mut extras), literal);
        }
        assert_eq!(domain.id_for_literal("missing"), None);
        assert!(extras.is_empty());
    }

    #[test]
    fn decodes_out_of_range_and_negative_ids_stably() {
        let plan = RelationalExpression::Project {
            input: Box::new(scan("items")),
            items: vec![
                ProjectionItem { expr: text("beta"), alias: ColumnName::new("a") },
                ProjectionItem { expr: text("alpha"), alias: ColumnName::new("b") },
            ],
        };
        let domain = TextDomain::from_plan(&plan);
        let mut extras = BTreeMap::new();

        assert_eq!(domain.decode(0, &mut extras), "alpha");
        assert_eq!(domain.decode(1, &mut extras), "beta");
        assert!(extras.is_empty());

        assert_eq!(domain.decode(-1, &mut extras), "s0");
        assert_eq!(domain.decode(99, &mut extras), "s1");
        assert_eq!(domain.decode(i128::MAX, &mut extras), "s2");
        assert_eq!(domain.decode(i128::MIN, &mut extras), "s3");

        assert_eq!(domain.decode(i128::MAX, &mut extras), "s2");
        assert_eq!(domain.decode(-1, &mut extras), "s0");
        assert_eq!(domain.decode(99, &mut extras), "s1");
        assert_eq!(domain.decode(i128::MIN, &mut extras), "s3");
        assert_eq!(extras.len(), 4);
    }

    #[test]
    fn avoids_collisions_when_query_contains_synthetic_names() {
        let plan = RelationalExpression::Project {
            input: Box::new(scan("items")),
            items: vec![
                ProjectionItem { expr: text("s0"), alias: ColumnName::new("a") },
                ProjectionItem { expr: text("s1"), alias: ColumnName::new("b") },
                ProjectionItem { expr: text("alpha"), alias: ColumnName::new("c") },
            ],
        };
        let domain = TextDomain::from_plan(&plan);
        let mut extras = BTreeMap::new();

        assert_eq!(domain.id_for_literal("alpha"), Some(0));
        assert_eq!(domain.id_for_literal("s0"), Some(1));
        assert_eq!(domain.id_for_literal("s1"), Some(2));

        assert_eq!(domain.decode(0, &mut extras), "alpha");
        assert_eq!(domain.decode(1, &mut extras), "s0");
        assert_eq!(domain.decode(2, &mut extras), "s1");
        assert_eq!(domain.decode(3, &mut extras), "s2");
        assert_eq!(domain.decode(-1, &mut extras), "s3");
        assert_eq!(domain.decode(3, &mut extras), "s2");
        assert_eq!(domain.decode(-1, &mut extras), "s3");
    }

    #[test]
    fn avoids_collisions_with_non_contiguous_synthetic_names() {
        let plan = RelationalExpression::Project {
            input: Box::new(scan("items")),
            items: vec![
                ProjectionItem { expr: text("s0"), alias: ColumnName::new("a") },
                ProjectionItem { expr: text("s2"), alias: ColumnName::new("b") },
            ],
        };
        let domain = TextDomain::from_plan(&plan);
        let mut extras = BTreeMap::new();

        assert_eq!(domain.decode(10, &mut extras), "s1");
        assert_eq!(domain.decode(11, &mut extras), "s3");
        assert_eq!(domain.decode(10, &mut extras), "s1");
        assert_eq!(domain.decode(11, &mut extras), "s3");
    }

    #[test]
    fn empty_plan_has_no_literals_and_allocates_from_s0() {
        let scan_only = TextDomain::from_plan(&scan("empty"));
        let int_lit = ScalarExpression::Literal(Literal::Int(42));
        let non_text_plan = RelationalExpression::Filter {
            input: Box::new(scan("empty")),
            predicate: binary(BinaryOp::Eq, col("id"), int_lit),
        };
        let non_text_domain = TextDomain::from_plan(&non_text_plan);
        assert_eq!(scan_only, non_text_domain);
        assert_eq!(scan_only.id_for_literal("s0"), None);
        assert_eq!(scan_only.id_for_literal(""), None);

        let mut extras = BTreeMap::new();
        assert_eq!(scan_only.decode(0, &mut extras), "s0");
        assert_eq!(scan_only.decode(0, &mut extras), "s0");
        assert_eq!(scan_only.decode(-1, &mut extras), "s1");
        assert_eq!(scan_only.decode(99, &mut extras), "s2");
    }
}
