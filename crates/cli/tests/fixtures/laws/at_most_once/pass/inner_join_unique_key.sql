-- @law at_most_once(listed_tokens)
SELECT l.symbol, c.close FROM listed_tokens l JOIN latest_candles c ON l.symbol = c.symbol
