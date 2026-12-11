-- @law at_most_once(candles -> matched_count, by = symbol)
SELECT symbol, matched_count FROM token_caps
