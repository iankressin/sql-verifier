-- @law finite(total)
SELECT payment_id, SUM(amount) AS total FROM payments GROUP BY payment_id
