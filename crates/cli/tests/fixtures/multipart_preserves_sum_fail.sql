-- @law preserves_sum(analytics.orders.amount -> total)
SELECT order_id, amount AS total
FROM analytics.orders
WHERE amount > 0
