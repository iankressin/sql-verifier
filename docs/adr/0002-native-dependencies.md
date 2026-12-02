# ADR 0002: Native dependencies — prebuilt Z3 and a bundled SQLite oracle

* Status: Accepted (SQL oracle section superseded by ADR 0003)
* Date: 2026-12-01

## Context

Two native libraries sit on the critical path. Compiling either from C/C++ source on every cold
build would add many minutes to agent and CI loops.

* **Z3** (`z3` 0.25 / `z3-sys` 0.14) is needed by `solver` at runtime.
* **A real SQL engine** is needed later as a differential-testing oracle. It is only for tests.

## Decision

### Z3

`solver` enables `prebuilt-z3` by default, which forwards to `z3/gh-release`. The `z3-sys` build
script downloads the official Z3 release archive from GitHub and links `libz3.a` statically.
The resulting binaries need no system Z3, rpath, or `DYLD_LIBRARY_PATH`/`LD_LIBRARY_PATH`.

* Supported targets are macOS (arm64, x64) and glibc Linux (x64, arm64). The current Linux
  asset needs glibc 2.38 or newer, which `ubuntu-latest` (24.04) satisfies and Ubuntu 22.04
  does not.
* The build script queries the GitHub API. Unauthenticated calls are limited to 60 per hour per
  IP, so CI exports `READ_ONLY_GITHUB_TOKEN` (the variable `z3-sys` reads) only to the jobs
  that compile. `Swatinem/rust-cache` keeps the downloaded archive in `target/` between runs.
* `vendored-z3` (forwarding to `z3/vendored`) builds Z3 from source with `cmake` for offline or
  fully reproducible release builds: `--no-default-features --features vendored-z3`. Enabling
  both features at once makes `z3-sys` fall back to `pkg-config`, so workspace commands never
  pass `--all-features`.

The download tooling (`reqwest`, `rustls`, `zip`) is a build dependency of `z3-sys` only. It
brings three licenses outside our allowlist, all permissive and none linked into our
binaries: `webpki-roots` (CDLA-Permissive-2.0), `libbz2-rs-sys` (bzip2-1.0.6), and `ppmd-rust`
(MIT-0). `deny.toml` grants per-crate exceptions for exactly these and skips duplicate-version
checks inside the `z3-sys` tree.

### SQL oracle

We will use `rusqlite` with the `bundled` feature. It compiles SQLite's C amalgamation in
seconds with no C++ toolchain. DuckDB's stricter, Postgres-like typing is attractive but its
bundled C++ build takes minutes on every cold cache.

* SQLite's type affinity is loose, so oracle schemas must be declared as `STRICT` tables and
  test data must avoid relying on implicit coercions.
* `rusqlite` is pinned in `[workspace.dependencies]` and may only appear as a
  `[dev-dependencies]` entry of `solver`. `deny.toml` restricts its direct dependents to `solver`,
  and `just policy` fails if `rusqlite`, `libsqlite3-sys`, or `duckdb` reach the `cli` runtime
  graph.

## Consequences

* A cold `cargo test` builds and runs the Z3 smoke test in about 30 seconds on Apple Silicon.
* Builds need network access to GitHub on a cold cache unless `vendored-z3` is used.
* If oracle fidelity to Postgres typing becomes the bottleneck, switching to `duckdb` means
  changing one workspace dependency and the oracle harness, and adding CI caching for its C++
  build. Record that as a new ADR superseding the SQL oracle section of this one.
