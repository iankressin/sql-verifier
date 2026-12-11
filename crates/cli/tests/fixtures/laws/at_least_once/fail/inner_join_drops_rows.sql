-- @law at_least_once(listed_tokens)
SELECT l.symbol, c.close FROM listed_tokens l JOIN candles c ON l.symbol = c.symbol
