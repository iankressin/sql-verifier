use crate::host::Host;
use crate::params::Form;
use crate::relation::Relation;

#[derive(Debug, Clone, Copy)]
pub struct Site<'a> {
    pub subject: &'a Relation<'a>,
    pub host: &'a dyn Host,
    pub form: Form,
}
