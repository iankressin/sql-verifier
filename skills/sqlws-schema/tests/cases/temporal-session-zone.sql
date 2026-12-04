-- @law not_null(close_time)
SELECT close_time FROM candles WHERE open_time >= TIMESTAMPTZ '2026-11-01 00:00:00+00' AND open_time < '2026-11-01 00:00:00';
