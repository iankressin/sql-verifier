# Factory rules

The checks command is `just fmt-check lint docs policy && just test ci`. Run it wherever a plan says `just check`. Add `--profile ci` to any other `cargo nextest run`. A cold build takes longer than ten minutes, so run it in the background and wait for it.

- The human-owned files are those in section 1 of `AGENTS.md` and every path in `CODEOWNERS`. Edit one only as the plan's guarded-files section says.
- Never touch `.github/`, `.claude/`, `.cursor/` or `factory/`.
- Never run `cargo insta accept` or `cargo insta review`, or set `INSTA_UPDATE` to anything but `no`. Never edit a `.snap` file by hand or commit a `.snap.new` file.
- Never delete a file under `proptest-regressions/` or remove a seed from one.
- Never raise a timeout or change a nextest profile. A Z3 test that times out is an encoding bug.
- Never weaken a lint, test, assertion or threshold to make a check pass.
- Add no dependency the plan does not name.
- Stage files by name. Never `git add -A`, `git add .` or `git commit -a`.
- Push only the pull request's branch. Never force-push, and never push to `main`.
- Comments and commits are public. Cite `path:line`. Leave out secrets, environment variables and details of the machine.
