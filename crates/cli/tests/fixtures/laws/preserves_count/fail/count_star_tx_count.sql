-- @law preserves_count(transactions -> tx_count)
SELECT b.hash, COUNT(*) AS tx_count FROM blocks b LEFT JOIN transactions t ON t.block_hash = b.hash GROUP BY b.hash
