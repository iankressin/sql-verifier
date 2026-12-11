-- @law no_overlap(open_time, close_time)
SELECT slot AS open_time, slot + 2 AS close_time FROM ticks
