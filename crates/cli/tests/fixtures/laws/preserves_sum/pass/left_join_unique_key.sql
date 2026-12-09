-- @law preserves_sum(orders.amount -> amount)
SELECT o.order_id, o.amount FROM orders o LEFT JOIN customers c ON o.customer_id = c.customer_id
