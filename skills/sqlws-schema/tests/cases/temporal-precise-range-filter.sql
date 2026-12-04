-- @law unique(open_time)
SELECT token, open_time, close_time FROM candles WHERE token = 'BTC' AND open_time <@ tstzrange('2026-11-01+00', '2026-11-08+00');
