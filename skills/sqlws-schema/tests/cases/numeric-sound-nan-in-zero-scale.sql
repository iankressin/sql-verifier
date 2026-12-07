-- @law preserves_sum(orders.total -> total)
SELECT total FROM orders WHERE total < total + 1;
