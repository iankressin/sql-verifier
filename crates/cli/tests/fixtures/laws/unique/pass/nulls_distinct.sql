-- @law unique(order_id, nulls_distinct = true)
SELECT order_id, payment_id FROM payments
