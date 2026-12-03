-- @law not_null(order_id)
SELECT o.order_id FROM refunds r LEFT JOIN orders o ON o.order_id = r.order_id WHERE r.order_id = 12345;
