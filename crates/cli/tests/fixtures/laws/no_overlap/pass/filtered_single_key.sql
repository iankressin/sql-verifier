-- @law no_overlap(open_time, close_time)
SELECT open_time, close_time FROM candles WHERE token = 'BTC' AND interval = 60
