-- @law at_most_once(listed_tokens, filtered = true)
SELECT l.symbol, c.close FROM listed_tokens l JOIN candles c ON l.symbol = c.symbol WHERE l.active = 1
