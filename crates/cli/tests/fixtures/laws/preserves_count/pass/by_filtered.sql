-- @law preserves_count(transactions, by = block_hash, filtered = true)
SELECT hash, block_hash FROM transactions WHERE status = 1
