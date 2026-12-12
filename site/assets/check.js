(() => {
  const VALUES = [-1, 0, 1];
  const BOUND = 3;

  const sumOf = (values) => values.reduce((total, v) => total + v, 0);

  const QUERIES = {
    join: ({ orders, payments }) =>
      orders.flatMap((order) => {
        const matches = payments.filter((p) => p.order_id === order.order_id);
        // SQL LEFT JOIN emits one row with NULL-padded right columns when no right-hand row matches, and one row per match otherwise.
        const copies = Math.max(matches.length, 1);
        return Array.from({ length: copies }, () => ({ order_id: order.order_id, total_amount: order.amount }));
      }),
    fixed: ({ orders }) => orders.map((order) => ({ order_id: order.order_id, total_amount: order.amount })),
  };

  const preservesSum = (db, output) => {
    const input = sumOf(db.orders.map((o) => o.amount));
    const result = sumOf(output.map((r) => r.total_amount));
    return { holds: input === result, input, result };
  };

  const multisets = (items, size, start = 0) => {
    if (size === 0) return [[]];
    const found = [];
    for (let i = start; i < items.length; i += 1) {
      for (const rest of multisets(items, size - 1, i)) found.push([items[i], ...rest]);
    }
    return found;
  };

  const tablesBySize = (columns) => {
    const tuples = VALUES.flatMap((a) => VALUES.map((b) => ({ [columns[0]]: a, [columns[1]]: b })));
    return Array.from({ length: BOUND + 1 }, (_, n) => multisets(tuples, n));
  };

  const distinct = (rows, key) => new Set(rows.map((r) => r[key])).size === rows.length;
  const allowed = (db) => distinct(db.orders, "order_id") && distinct(db.payments, "payment_id");

  const sizesAt = (k) => {
    const pairs = [];
    for (let o = 0; o <= k; o += 1) {
      for (let p = 0; p <= k; p += 1) {
        if (k === 1 || o === k || p === k) pairs.push([o, p]);
      }
    }
    return pairs.sort((a, b) => a[0] + a[1] - (b[0] + b[1]));
  };

  const search = (queryId) => {
    const run = QUERIES[queryId];
    const orderTables = tablesBySize(["order_id", "amount"]);
    const paymentTables = tablesBySize(["payment_id", "order_id"]);
    let tried = 0;
    for (let k = 1; k <= BOUND; k += 1) {
      for (const [o, p] of sizesAt(k)) {
        for (const orders of orderTables[o]) {
          for (const payments of paymentTables[p]) {
            const db = { orders, payments };
            if (!allowed(db)) continue;
            tried += 1;
            const output = run(db);
            const verdict = preservesSum(db, output);
            if (!verdict.holds) return { holds: false, tried, bound: k, db, output, ...verdict };
          }
        }
      }
    }
    return { holds: true, tried, bound: BOUND };
  };

  window.SQLWS_CHECK = { search, BOUND, VALUES };
})();
