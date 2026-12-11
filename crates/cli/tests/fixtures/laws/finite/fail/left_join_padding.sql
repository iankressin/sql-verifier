-- @law finite(amount)
SELECT t.transfer_id, p.amount FROM transfers t LEFT JOIN payments p ON t.payment_id = p.payment_id
