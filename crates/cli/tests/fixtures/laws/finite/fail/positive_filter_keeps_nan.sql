-- @law finite(amount)
SELECT transfer_id, amount FROM transfers WHERE amount > 0 AND amount <> 'Infinity'::numeric
