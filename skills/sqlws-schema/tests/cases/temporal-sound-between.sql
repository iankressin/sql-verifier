-- @law unique(token)
SELECT token FROM candles WHERE open_time BETWEEN '2026-11-01' AND '2026-11-02';
