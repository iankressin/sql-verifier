-- @law not_null(close_time)
SELECT close_time FROM candles WHERE open_time <= '01/11/2026';
