# Fixture plan

This plan is a fixture for a later live run. It is not executed by the unit tests.

Two tasks add a test-only function in different frontend files. A third task depends on both and calls both. None of them edit a guarded path.

### Task 1: Add the left probe

Add `pub fn factory_probe_left() -> i64 { 1 }` to `crates/frontend/src/span.rs`.
Add a unit test in that file that asserts the function returns 1.
Run `cargo nextest run -p frontend --profile ci factory_probe_left`.

### Task 2: Add the right probe

Add `pub fn factory_probe_right() -> i64 { 2 }` to `crates/frontend/src/host.rs`.
Add a unit test in that file that asserts the function returns 2.
Run `cargo nextest run -p frontend --profile ci factory_probe_right`.

### Task 3: Call both probes

This task depends on task 1 and task 2.
Add `pub fn factory_probe_sum() -> i64 { factory_probe_left() + factory_probe_right() }` to `crates/frontend/src/prepare.rs`, with the two imports.
Add a unit test that asserts the sum is 3.
Run `cargo nextest run -p frontend --profile ci factory_probe_sum`.
