-- @law not_null(customer_id)
SELECT o.customer_id
FROM orders o
WHERE o.customer_id IN (1, 2) OR o.customer_id NOT IN (1, 2)
