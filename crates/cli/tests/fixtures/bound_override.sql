-- @bound 4
-- @law unique(order_id)
-- @law not_null(order_id)
SELECT o.order_id, o.amount AS total_amount
FROM orders o
