-- @law at_least_once(listed_tokens, filtered = true)
SELECT l.symbol, c.close FROM listed_tokens l LEFT JOIN candles c ON l.symbol = c.symbol WHERE l.active = 1 AND c.close > 0
