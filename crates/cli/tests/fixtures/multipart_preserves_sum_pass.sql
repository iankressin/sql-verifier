-- @law preserves_sum(analytics.orders.amount -> total)
SELECT order_id, SUM(amount) AS total
FROM analytics.orders
GROUP BY order_id
