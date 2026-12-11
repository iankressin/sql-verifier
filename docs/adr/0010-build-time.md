# ADR 0010: Prebuilt DuckDB oracle and line-tables-only debuginfo for dependencies

* Status: Accepted (amends the DuckDB pin in ADR 0003)
* Date: 2026-12-11

## Context

A cold `cargo build --workspace --all-targets` took 197 to 231 s on an M2 Pro (10 cores), and a
cold `just check` took 431 s. Most of that time came from one dependency:

* `duckdb` with `bundled` compiles DuckDB 2.0.1 from about 300 C++ files with `cc`. That is
  about 490 CPU-seconds even at `-O0`. The C++ build was the critical path at 130 to 190 s.
  The dev profile also passed `-g -DDEBUG`, which adds debuginfo and DuckDB's debug-only
  verification paths. This made the build slower and made the oracle tests about 4x slower.
* Dependencies were built with full debuginfo. Few people step into dependency code, and DWARF
  generation was about 12% of the remaining Rust CPU time.

Compiler flags do not fix the C++ cost. `-O0` is already the fastest level (`-O1` doubles the
time). Frontend parsing and template instantiation take 64% of each file. Other flags,
including visibility, dropping the `cc` defaults, `-global-isel=0`, and
`_LIBCPP_REMOVE_TRANSITIVE_INCLUDES`, changed the time by less than 3%.

## Decision

* We will depend on `duckdb = { version = "1.20001.0", default-features = false,
  features = ["download-lib"] }` instead of `features = ["bundled"]`. `libduckdb-sys`
  ships a `.duckdb-release` pin naming the DuckDB commit (`8d78114`, v2.0.1) its bindings were
  generated from. Its build script downloads that commit's official shared library from
  `install.duckdb.org`, a 41 MB archive that takes about 2 s. The build script caches the
  archive in `target/duckdb-download` and copies `libduckdb` into `OUT_DIR`. Cargo and nextest
  put `OUT_DIR` on the loader path when they run test binaries.
* We will build every non-workspace package with line tables only in the dev profile:
  `[profile.dev.package."*"] debug = "line-tables-only"`. Workspace crates keep full
  debuginfo. Turning debuginfo off entirely (`debug = false`) measured within noise of line
  tables, so we keep file and line numbers in dependency backtraces.

## Consequences

* A cold all-targets build drops to 32 to 39 s, a cold `just check` to about 70 s, and the
  nextest suite from about 36 s to about 8 s, because the release DuckDB build is optimized.
* The oracle is still the real DuckDB at the same version. It is the official release build,
  so ICU, JSON and Parquet are linked in. `oracle/db.rs` already pins `TimeZone = 'UTC'`
  when ICU is loaded, so `TIMESTAMPTZ` semantics match the previous ICU-less build.
* A cold build needs to reach `install.duckdb.org`, in the same way that `prebuilt-z3` needs
  GitHub. A plain `cargo build -p sqlws` is unaffected because `duckdb` stays a
  `solver` dev-dependency. `just oracle-isolation` and `deny.toml` still enforce this.
* To run a solver test binary directly, outside `cargo test` or `cargo nextest`, set
  `DYLD_FALLBACK_LIBRARY_PATH` (macOS) or `LD_LIBRARY_PATH` (Linux) to the `libduckdb-sys`
  `OUT_DIR`.
* Backtraces through dependency frames keep file and line numbers, but a debugger cannot show
  local variables or types in dependency code. To debug into a dependency, override it
  locally, for example with `[profile.dev.package.sqlparser] debug = true`.
* Not adopted: caching the Z3 archive outside `target/` with a `[target.<triple>.z3]` links
  override. Cargo passes `rustc-link-search` through verbatim instead of resolving it relative
  to the config file, and stable Cargo has no config `include`, so the override would need a
  machine-specific absolute path.
