-- @law preserves_count(transactions, filtered = true)
SELECT t.hash, b.number FROM transactions t LEFT JOIN blocks b ON t.block_hash = b.hash WHERE status = 1
