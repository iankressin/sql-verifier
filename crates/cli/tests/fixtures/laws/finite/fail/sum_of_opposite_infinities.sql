-- @law finite(total)
WITH sums AS (SELECT SUM(amount) AS total FROM transfers WHERE amount <> 'NaN'::numeric)
SELECT total FROM sums WHERE total <> 'Infinity'::numeric AND total <> '-Infinity'::numeric
