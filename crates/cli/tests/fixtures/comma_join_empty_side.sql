-- @law at_least_once(orders)
SELECT o.order_id
FROM orders o, payments p
