use sqlws_ir::Timestamp;

pub(crate) fn duckdb_max_timestamp() -> Timestamp {
    Timestamp::from_micros(i64::MAX - 1 - 946_684_800_000_000)
        .expect("DuckDB's largest finite timestamp lies inside PostgreSQL's range")
}
