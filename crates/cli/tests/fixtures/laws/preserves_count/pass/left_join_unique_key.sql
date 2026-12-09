-- @law preserves_count(transactions)
SELECT t.hash, b.number FROM transactions t LEFT JOIN blocks b ON t.block_hash = b.hash
