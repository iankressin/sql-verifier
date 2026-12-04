-- @law not_null(listed_on)
SELECT listed_on FROM candles WHERE listed_on < DATE '2026-11-01';
