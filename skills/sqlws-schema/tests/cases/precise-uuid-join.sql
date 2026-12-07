-- @law unique(order_id)
SELECT o.order_id FROM orders o JOIN customers c ON c.id = o.customer_id;
