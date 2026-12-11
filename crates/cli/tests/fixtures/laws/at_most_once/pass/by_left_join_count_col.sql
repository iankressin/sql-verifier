-- @law at_most_once(candles -> candle_count, by = symbol)
SELECT l.symbol, COUNT(c.open_time) AS candle_count FROM listed_tokens l LEFT JOIN candles c ON l.symbol = c.symbol GROUP BY l.symbol
