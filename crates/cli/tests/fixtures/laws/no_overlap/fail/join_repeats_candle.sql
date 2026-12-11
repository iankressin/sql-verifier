-- @law no_overlap(open_time, close_time, by = (token, interval))
SELECT c.token, c.interval, c.open_time, c.close_time FROM candles c JOIN tags t ON c.token = t.token
