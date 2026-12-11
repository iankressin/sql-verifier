-- @law at_most_once(candles)
SELECT c.symbol, c.open_time, c.close FROM candles c JOIN raw_listed_tokens l ON c.symbol = l.symbol
