-- @law no_overlap(open_time, close_time, by = (token, interval))
SELECT token, interval, open_time, close_time FROM raw_windows
