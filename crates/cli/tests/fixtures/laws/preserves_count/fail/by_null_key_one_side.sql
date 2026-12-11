-- @law preserves_count(transactions, by = block_hash)
SELECT hash, block_hash FROM transactions WHERE block_hash IS NOT NULL
