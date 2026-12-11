-- @law at_most_once(listed_tokens, filtered = true)
SELECT l.symbol FROM listed_tokens l JOIN latest_candles c ON l.symbol = c.symbol WHERE l.active = 1 AND c.close > 0
