-- @law unique(order_id)
SELECT o.order_id
FROM orders o, payments p
WHERE p.order_id NOT IN (o.order_id, NULL)
