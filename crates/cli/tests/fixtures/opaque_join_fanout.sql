-- @law unique(account_id)
SELECT a.account_id, e.entry_id
FROM accounts a
LEFT JOIN entries e ON a.account_id = e.account_id
