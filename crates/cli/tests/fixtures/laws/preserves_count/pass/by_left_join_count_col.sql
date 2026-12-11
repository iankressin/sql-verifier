-- @law preserves_count(confirmed_transactions -> tx_count, by = (block_hash -> hash))
SELECT b.hash, COUNT(t.hash) AS tx_count FROM blocks b LEFT JOIN confirmed_transactions t ON t.block_hash = b.hash GROUP BY b.hash
