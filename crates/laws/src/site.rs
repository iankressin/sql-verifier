use sqlws_ir::TableName;

use crate::host::Host;
use crate::params::Form;
use crate::relation::Relation;

#[derive(Debug, Clone, Copy)]
pub struct Site<'a> {
    pub subject: &'a Relation<'a>,
    pub host: &'a dyn Host,
    pub form: Form,
}

impl Site<'_> {
    pub(crate) fn tables(&self) -> Vec<TableName> {
        self.subject.catalog().tables.keys().cloned().collect()
    }
}
