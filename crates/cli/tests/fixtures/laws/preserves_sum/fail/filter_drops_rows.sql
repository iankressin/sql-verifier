-- @law preserves_sum(orders.amount -> amount)
SELECT order_id, amount FROM orders WHERE amount > 0
