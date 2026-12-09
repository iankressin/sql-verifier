use sqlws_ir::{AggOp, ColumnName, IrError};

use crate::relation::Relation;
use crate::shared::logic::{gt, int, is_true};

#[derive(Debug, Clone)]
pub(crate) struct Repeated<'c> {
    pub(crate) rows: Relation<'c>,
    pub(crate) copies: ColumnName,
}

pub(crate) fn repeated<'c>(
    rows: Relation<'c>,
    keys: &[ColumnName],
) -> Result<Repeated<'c>, IrError> {
    let kept = rows.keep(keys)?;
    let copies = kept.fresh_name("copies");
    let groups = kept.group(keys, vec![(AggOp::CountStar, copies.clone())])?;
    let count = groups.col(&copies)?;
    let rows = groups.filter(is_true(gt(count, int(1))))?;
    Ok(Repeated { rows, copies })
}
