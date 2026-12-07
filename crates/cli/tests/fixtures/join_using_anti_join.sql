-- @law unique(order_id)
-- @law not_null(order_id)
SELECT order_id, o.amount
FROM orders o
LEFT JOIN payments p USING (order_id)
WHERE p.order_id IS NULL
