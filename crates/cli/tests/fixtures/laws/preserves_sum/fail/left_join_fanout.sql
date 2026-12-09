-- @law preserves_sum(orders.amount -> amount)
SELECT o.order_id, o.amount FROM orders o LEFT JOIN payments p ON o.order_id = p.order_id
