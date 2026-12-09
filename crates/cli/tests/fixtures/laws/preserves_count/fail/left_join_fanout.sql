-- @law preserves_count(blocks)
SELECT b.hash, t.hash AS tx_hash FROM blocks b LEFT JOIN transactions t ON t.block_hash = b.hash
