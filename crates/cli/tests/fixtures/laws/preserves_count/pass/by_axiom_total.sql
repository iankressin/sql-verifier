-- @law preserves_count(events -> tx_count, by = (block_hash -> hash))
SELECT hash, tx_count FROM event_counts
