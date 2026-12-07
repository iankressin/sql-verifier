-- @law unique(order_id)
-- @law not_null(order_id)
-- @law not_null(merged_id)
SELECT j.*, j.order_id AS merged_id, o.amount
FROM orders o
LEFT JOIN payments p USING (order_id) AS j
WHERE p.order_id IS NULL
