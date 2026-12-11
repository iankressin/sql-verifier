-- @law unique(order_id)
SELECT o.order_id, o.amount
FROM orders o, payments p
WHERE p.order_id = o.order_id
ORDER BY o.order_id
