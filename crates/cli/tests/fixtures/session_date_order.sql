-- @law unique(event_day)
SELECT event_id, event_day
FROM events
WHERE event_day BETWEEN '03/02/2026' AND '02/03/2026'
