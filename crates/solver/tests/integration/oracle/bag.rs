use sqlws_ir::{Row, TableInstance};

use super::error::OracleError;

pub(crate) fn assert_bag_eq(
    expected: &TableInstance,
    actual: &TableInstance,
) -> Result<(), OracleError> {
    if expected.columns != actual.columns {
        return Err(OracleError::OutputColumnsMismatch {
            expected: expected.columns.clone(),
            actual: actual.columns.clone(),
        });
    }
    if !bags_equal(&expected.rows, &actual.rows) {
        return Err(OracleError::OutputBagMismatch {
            expected: expected.clone(),
            actual: actual.clone(),
        });
    }
    Ok(())
}

// SQL results use bag (multiset) semantics: row order is ignored and multiplicities must match.
fn bags_equal(expected: &[Row], actual: &[Row]) -> bool {
    if expected.len() != actual.len() {
        return false;
    }
    let mut expected_sorted: Vec<&Row> = expected.iter().collect();
    let mut actual_sorted: Vec<&Row> = actual.iter().collect();
    expected_sorted.sort_unstable();
    actual_sorted.sort_unstable();
    expected_sorted == actual_sorted
}
