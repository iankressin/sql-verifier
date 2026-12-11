#![cfg(test)]

#[path = "integration/aggregations.rs"]
mod aggregations;
#[path = "integration/claims.rs"]
mod claims;
#[path = "integration/core_solver.rs"]
mod core_solver;
#[path = "integration/finite.rs"]
mod finite;
#[path = "integration/fuzz/mod.rs"]
mod fuzz;
#[path = "integration/fuzz_oracle.rs"]
mod fuzz_oracle;
#[path = "integration/input_domain.rs"]
mod input_domain;
#[path = "integration/law_checks/mod.rs"]
mod law_checks;
#[path = "integration/multipart.rs"]
mod multipart;
#[path = "integration/numeric.rs"]
mod numeric;
#[path = "integration/opaque.rs"]
mod opaque;
#[path = "integration/oracle/mod.rs"]
mod oracle;
#[path = "integration/oracle_tests/mod.rs"]
mod oracle_tests;
#[path = "integration/support/mod.rs"]
mod support;
#[path = "integration/temporal.rs"]
mod temporal;
#[path = "integration/typed_null.rs"]
mod typed_null;
