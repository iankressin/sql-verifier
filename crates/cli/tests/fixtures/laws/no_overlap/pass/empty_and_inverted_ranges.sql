-- @law no_overlap(open_time, close_time)
SELECT open_time, close_time FROM raw_windows WHERE open_time >= close_time
