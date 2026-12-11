-- @law at_least_once(candles -> row_count, by = symbol)
SELECT l.symbol, COUNT(*) AS row_count FROM listed_tokens l LEFT JOIN candles c ON l.symbol = c.symbol GROUP BY l.symbol
