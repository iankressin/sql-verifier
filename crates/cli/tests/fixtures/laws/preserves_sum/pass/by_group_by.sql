-- @law preserves_sum(orders.amount -> total, by = customer_id)
SELECT customer_id, SUM(amount) AS total FROM orders GROUP BY customer_id
