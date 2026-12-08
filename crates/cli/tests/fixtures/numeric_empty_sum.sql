-- @law not_null(total)
SELECT SUM(o.amount) AS total
FROM orders o
