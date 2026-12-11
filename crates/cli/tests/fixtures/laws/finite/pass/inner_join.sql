-- @law finite(amount)
SELECT t.transfer_id, p.amount FROM transfers t JOIN payments p ON t.payment_id = p.payment_id
