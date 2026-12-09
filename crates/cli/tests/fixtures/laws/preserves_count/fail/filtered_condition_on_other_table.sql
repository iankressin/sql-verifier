-- @law preserves_count(transactions, filtered = true)
SELECT t.hash FROM transactions t LEFT JOIN blocks b ON t.block_hash = b.hash WHERE b.number > 0
