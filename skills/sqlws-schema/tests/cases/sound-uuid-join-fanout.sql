-- @law unique(id)
SELECT c.id FROM customers c JOIN orders o ON o.customer_id = c.id;
