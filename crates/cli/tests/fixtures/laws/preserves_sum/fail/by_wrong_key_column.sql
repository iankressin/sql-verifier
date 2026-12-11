-- @law preserves_sum(orders.amount -> total, by = (customer_id -> order_id))
SELECT order_id, SUM(amount) AS total FROM orders GROUP BY order_id
