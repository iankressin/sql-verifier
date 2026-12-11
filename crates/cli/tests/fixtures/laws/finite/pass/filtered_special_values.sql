-- @law finite(amount)
SELECT amount FROM transfers WHERE amount > '-Infinity'::numeric AND amount < 'Infinity'::numeric
