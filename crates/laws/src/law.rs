use sqlws_ir::{IrError, LawName, Probe};

use crate::call::{Args, Call};
use crate::example::Example;
use crate::host::HostError;
use crate::params::{Form, Params};
use crate::shared::world::{World, WorldError};
use crate::site::Site;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub struct LawDoc {
    pub name: &'static str,
    pub meaning: &'static str,
}

pub(crate) trait Law: Sized {
    const DOC: LawDoc;
    const PARAMS: Params;
    fn bind(args: &mut Args<'_>, site: &Site<'_>) -> Result<Self, LawError>;
    fn probes(&self, site: &Site<'_>) -> Result<Vec<Probe>, LawError>;
    fn holds(&self, world: &World<'_>) -> Result<bool, WorldError>;
    fn candidates(site: &Site<'_>) -> Vec<Call>;
    fn examples() -> Vec<Example>;
}

#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub enum LawError {
    #[error("unknown law `{law}`")]
    UnknownLaw { law: LawName },
    #[error("`{law}` has no {form} form")]
    FormNotOpen { law: LawName, form: Form },
    #[error("`{law}` takes no `{field}`")]
    UnknownField { law: LawName, field: String },
    #[error("`{law}` needs `{field}`")]
    MissingField { law: LawName, field: &'static str },
    #[error("`{law}`: `{field}` must be {expected}")]
    WrongKind { law: LawName, field: &'static str, expected: &'static str },
    #[error("`{law}` did not read `{field}`")]
    UnreadField { law: LawName, field: String },
    #[error(transparent)]
    Ir(#[from] IrError),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    World(#[from] WorldError),
}
