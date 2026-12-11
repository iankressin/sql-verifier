-- @law preserves_sum(orders.amount -> total, by = (customer_id -> cust))
SELECT customer_id AS cust, SUM(amount) AS total FROM orders GROUP BY customer_id
