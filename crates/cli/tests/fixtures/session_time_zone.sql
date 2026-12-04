-- @law unique(event_day)
SELECT event_id, event_day, seen_at
FROM events
WHERE seen_at >= DATE '2026-11-01'
  AND seen_at < TIMESTAMPTZ '2026-11-01 00:00:00+00'
