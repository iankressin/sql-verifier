-- @law not_null(email)
SELECT c.email FROM orders o LEFT JOIN customers c ON c.id = o.customer_id;
