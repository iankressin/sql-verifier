-- @law unique(order_id)
SELECT o.order_id, p.payment_id FROM orders o LEFT JOIN payments p ON o.customer_id = p.payment_id
