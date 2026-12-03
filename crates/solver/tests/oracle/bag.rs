use sqlws_ir::{Row, TableInstance};

use super::error::OracleError;

/// # Errors
/// Returns [`OracleError`] if the output columns or row multisets do not match.
pub fn assert_bag_eq(expected: &TableInstance, actual: &TableInstance) -> Result<(), OracleError> {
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
    let expected_counts = row_multiplicities(expected);
    let actual_counts = row_multiplicities(actual);
    if expected_counts.len() != actual_counts.len() {
        return false;
    }
    expected_counts.iter().all(|entry| actual_counts.contains(entry))
}

fn row_multiplicities(rows: &[Row]) -> Vec<(&Row, usize)> {
    let mut counts: Vec<(&Row, usize)> = Vec::new();
    for row in rows {
        if let Some((_, count)) = counts.iter_mut().find(|entry| entry.0 == row) {
            *count += 1;
        } else {
            counts.push((row, 1));
        }
    }
    counts
}
