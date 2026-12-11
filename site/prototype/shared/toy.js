(() => {
  const SCHEMA_TOML = `[[tables]]
name = "orders"
columns = [
  { name = "order_id", type = "int", nullable = false },
  { name = "amount", type = "int", nullable = false },
]

[[tables]]
name = "payments"
columns = [
  { name = "payment_id", type = "int", nullable = false },
  { name = "order_id", type = "int", nullable = false },
]

[[axioms]]
kind = "unique"
table = "orders"
columns = ["order_id"]

[[axioms]]
kind = "unique"
table = "payments"
columns = ["payment_id"]`;

  const TABLES = {
    orders: { columns: ["order_id", "amount"] },
    payments: { columns: ["payment_id", "order_id"] },
  };

  const sumOrNull = (values) => {
    const present = values.filter((v) => v !== null);
    return present.length === 0 ? null : present.reduce((a, b) => a + b, 0);
  };

  const matchesFor = (order, payments) => payments.filter((p) => p.order_id === order.order_id);

  const QUERIES = {
    left_join: {
      label: "LEFT JOIN payments",
      short: "Join every order to its payments",
      columns: ["order_id", "total_amount"],
      sql: `SELECT o.order_id, o.amount AS total_amount
FROM orders o
LEFT JOIN payments p ON o.order_id = p.order_id`,
      run: ({ orders, payments }) =>
        orders.flatMap((o) => {
          const matches = matchesFor(o, payments);
          if (matches.length === 0) return [{ order_id: o.order_id, total_amount: o.amount }];
          return matches.map(() => ({ order_id: o.order_id, total_amount: o.amount }));
        }),
    },
    inner_join: {
      label: "JOIN payments",
      short: "Keep only orders that have a payment",
      columns: ["order_id", "total_amount"],
      sql: `SELECT o.order_id, o.amount AS total_amount
FROM orders o
JOIN payments p ON o.order_id = p.order_id`,
      run: ({ orders, payments }) =>
        orders.flatMap((o) => matchesFor(o, payments).map(() => ({ order_id: o.order_id, total_amount: o.amount }))),
    },
    distinct_join: {
      label: "SELECT DISTINCT + LEFT JOIN",
      short: "Join, then drop duplicate rows",
      columns: ["order_id", "total_amount"],
      sql: `SELECT DISTINCT o.order_id, o.amount AS total_amount
FROM orders o
LEFT JOIN payments p ON o.order_id = p.order_id`,
      run: (db) => {
        const seen = new Set();
        return QUERIES.left_join.run(db).filter((row) => {
          const key = `${row.order_id}|${row.total_amount}`;
          if (seen.has(key)) return false;
          seen.add(key);
          return true;
        });
      },
    },
    plain: {
      label: "Orders only",
      short: "Read orders, no join",
      columns: ["order_id", "total_amount"],
      sql: `SELECT o.order_id, o.amount AS total_amount
FROM orders o`,
      run: ({ orders }) => orders.map((o) => ({ order_id: o.order_id, total_amount: o.amount })),
    },
    sum_all: {
      label: "SUM over orders",
      short: "Add up every amount",
      columns: ["total_amount"],
      sql: `SELECT SUM(o.amount) AS total_amount
FROM orders o`,
      run: ({ orders }) => [{ total_amount: sumOrNull(orders.map((o) => o.amount)) }],
    },
  };

  const fmt = (v) => (v === null ? "NULL" : String(v));

  const LAWS = {
    preserves_sum: {
      label: "preserves_sum(orders.amount -> total_amount)",
      plain: "The total of amount must not change",
      needs: ["total_amount"],
      check: (db, out) => {
        const input = sumOrNull(db.orders.map((o) => o.amount)) ?? 0;
        const output = sumOrNull(out.map((r) => r.total_amount)) ?? 0;
        if (input === output) return { holds: true };
        return {
          holds: false,
          violation: `SUM(total_amount) = ${output}, SUM(public.orders.amount) = ${input}`,
        };
      },
    },
    unique: {
      label: "unique(order_id)",
      plain: "No order_id may appear twice",
      needs: ["order_id"],
      check: (db, out) => {
        const counts = new Map();
        out.forEach((r) => counts.set(r.order_id, (counts.get(r.order_id) ?? 0) + 1));
        const dup = [...counts.entries()].find(([, n]) => n > 1);
        if (!dup) return { holds: true };
        return { holds: false, violation: `order_id = ${fmt(dup[0])} appears in ${dup[1]} rows` };
      },
    },
    not_null: {
      label: "not_null(total_amount)",
      plain: "total_amount is never NULL",
      needs: ["total_amount"],
      check: (db, out) => {
        const bad = out.find((r) => r.total_amount === null);
        if (!bad) return { holds: true };
        return { holds: false, violation: "total_amount is NULL" };
      },
    },
    preserves_count: {
      label: "preserves_count(orders)",
      plain: "One output row per order",
      needs: ["order_id"],
      check: (db, out) => {
        if (out.length === db.orders.length) return { holds: true };
        return {
          holds: false,
          violation: `COUNT(output) = ${out.length}, COUNT(public.orders) = ${db.orders.length}`,
        };
      },
    },
  };

  const AXIOMS = {
    unique_payment_order: {
      label: "unique(payments.order_id)",
      plain: "Each order has at most one payment",
      toml: `[[axioms]]
kind = "unique"
table = "payments"
columns = ["order_id"]`,
      holds: (db) => new Set(db.payments.map((p) => p.order_id)).size === db.payments.length,
    },
    payment_has_order: {
      label: "foreign_key(payments.order_id -> orders.order_id)",
      plain: "Every payment points at a real order",
      toml: `[[axioms]]
kind = "foreign_key"
child_table = "payments"
child_column = "order_id"
parent_table = "orders"
parent_column = "order_id"`,
      holds: (db) => db.payments.every((p) => db.orders.some((o) => o.order_id === p.order_id)),
    },
  };

  const baseAxiomsHold = (db) =>
    new Set(db.orders.map((o) => o.order_id)).size === db.orders.length &&
    new Set(db.payments.map((p) => p.payment_id)).size === db.payments.length;

  const lawsFor = (queryId) =>
    Object.keys(LAWS).filter((id) => LAWS[id].needs.every((c) => QUERIES[queryId].columns.includes(c)));

  const evaluate = (queryId, lawId, db) => {
    const output = QUERIES[queryId].run(db);
    return { output, ...LAWS[lawId].check(db, output) };
  };

  const multisets = (items, size, start = 0) => {
    if (size === 0) return [[]];
    const result = [];
    for (let i = start; i < items.length; i += 1) {
      multisets(items, size - 1, i).forEach((rest) => result.push([items[i], ...rest]));
    }
    return result;
  };

  const tablesUpTo = (columns, maxRows, values) => {
    const tuples = values.flatMap((a) => values.map((b) => ({ [columns[0]]: a, [columns[1]]: b })));
    const byRows = [];
    for (let n = 0; n <= maxRows; n += 1) byRows.push(multisets(tuples, n));
    return byRows;
  };

  const search = ({ query, law, axioms = [], bound = 3, values = [-1, 0, 1] }) => {
    const trace = [];
    let tried = 0;
    const ordersByRows = tablesUpTo(TABLES.orders.columns, bound, values);
    const paymentsByRows = tablesUpTo(TABLES.payments.columns, bound, values);
    for (let k = 1; k <= bound; k += 1) {
      let triedAtK = 0;
      const pairs = [];
      for (let o = 0; o <= k; o += 1) {
        for (let p = 0; p <= k; p += 1) {
          if (o === k || p === k || k === 1) pairs.push([o, p]);
        }
      }
      pairs.sort((x, y) => x[0] + x[1] - (y[0] + y[1]));
      for (const [o, p] of pairs) {
        for (const orders of ordersByRows[o]) {
          for (const payments of paymentsByRows[p]) {
            const db = { orders, payments };
            if (!baseAxiomsHold(db)) continue;
            if (!axioms.every((id) => AXIOMS[id].holds(db))) continue;
            tried += 1;
            triedAtK += 1;
            const result = evaluate(query, law, db);
            if (!result.holds) {
              trace.push({ k, tried: triedAtK, found: true });
              return {
                verdict: "fail",
                bound: k,
                maxBound: bound,
                tried,
                trace,
                db,
                output: result.output,
                violation: result.violation,
                inputRows: orders.length + payments.length,
              };
            }
          }
        }
      }
      trace.push({ k, tried: triedAtK, found: false });
    }
    return { verdict: "pass", bound, maxBound: bound, tried, trace };
  };

  window.SQLWS_TOY = {
    SCHEMA_TOML,
    TABLES,
    QUERIES,
    LAWS,
    AXIOMS,
    lawsFor,
    evaluate,
    search,
    baseAxiomsHold,
    format: fmt,
    NOTE: "This page checks small databases one by one, with values -1, 0 and 1. sqlws does not enumerate: it asks the Z3 solver, which reasons about every integer at once.",
  };
})();
