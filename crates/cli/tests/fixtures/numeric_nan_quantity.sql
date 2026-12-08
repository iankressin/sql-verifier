-- @law preserves_sum(stock.quantity -> quantity)
SELECT item_id, quantity
FROM stock
WHERE quantity + 1 > quantity
