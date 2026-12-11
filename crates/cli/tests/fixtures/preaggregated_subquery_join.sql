-- @law unique(order_id)
-- @law preserves_sum(orders.amount -> amount)
SELECT o.order_id, o.amount, s.paid
FROM orders o
LEFT JOIN (
  SELECT order_id, COUNT(*) AS paid
  FROM payments
  GROUP BY order_id
) s ON s.order_id = o.order_id
ORDER BY o.order_id
