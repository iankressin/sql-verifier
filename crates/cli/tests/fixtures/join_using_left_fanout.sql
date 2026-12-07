-- @law unique(order_id)
-- @law preserves_sum(orders.amount -> amount)
-- @law unique(order_id, payment_id)
SELECT *
FROM orders o
LEFT JOIN payments p USING (order_id)
