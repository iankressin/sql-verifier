# Factory rules

## Checks

Where a plan says `just check`, run the first row that fits instead. CI runs everything again on the pull request.

| When | Run |
| --- | --- |
| Only Markdown outside `crates/` changed | Nothing |
| A task is done | The task checks: `just fmt`, `just lint`, then for each crate it changed, `INSTA_UPDATE=no cargo nextest run --workspace --profile ci -E 'package(=<name>)'` |
| A wave is combined, or a review finding is fixed | The full checks: `just fmt-check lint docs policy && just test ci` |

Run each set of checks under one lock, so parallel tasks don't slow each other's tests past their time limit: `flock /tmp/factory-checks bash -c '<commands>'`. If a test still times out, run it alone under the lock. If it passes there, load was the cause, so run the checks again.

Add `--workspace --profile ci` to any other `cargo nextest run`, and pick tests with `-E`. Using `-p` instead rebuilds the dependencies. Building from an empty `target/` takes about 20 minutes, so run it in the background and wait for it.

## Limits

- The human-owned files are those in section 1 of `AGENTS.md` and every path in `CODEOWNERS`. Edit one only as the plan's guarded-files section says.
- Never touch `.github/`, `.claude/`, `.cursor/` or `factory/`.
- Never run `cargo insta accept` or `cargo insta review`, or set `INSTA_UPDATE` to anything but `no`. Never edit a `.snap` file by hand or commit a `.snap.new` file.
- Never delete a file under `proptest-regressions/` or remove a seed from one.
- Never raise a timeout or change a nextest profile. A Z3 test that times out when run alone is an encoding bug.
- Never weaken a lint, test, assertion or threshold to make a check pass.
- Add no dependency the plan does not name.
- Stage files by name. Never `git add -A`, `git add .` or `git commit -a`.
- Push only the pull request's branch. Never force-push, and never push to `main`.
- Comments and commits are public. Cite `path:line`. Leave out secrets, environment variables and details of the machine.
