# Integrate wave {{wave}}

Merge this wave into the plan branch. Keep every task's changes.

## Inputs

- Plan `{{planName}}`. Wave {{wave}}. Last wave: {{last}}.
- Integration branch `{{integrationBranch}}`. Push only that branch.
- Task branches, one per line:

{{taskBranches}}

- Each task's report:

{{reports}}

- Checks command: `{{checksCommand}}`.
- The graph comment, then the plan.

{{graph}}

{{plan}}

## Do

1. Read `AGENTS.md` first.
2. In task-id order, merge each task branch above into `{{integrationBranch}}` with `git merge --no-ff`.
3. Resolve conflicts by reading both tasks' text, and keep both tasks' changes.
4. Run `just fmt`, then the checks command. Fix up to 3 rounds. A failure the plan says to expect at this point is not a failure.
5. Commit fixes as `Integrate wave {{wave}}: <summary>`, then push `{{integrationBranch}}`.
6. When `{{last}}` is `true`, write the pull request body the build prompt's Output section describes: the plan version, one line per task, the model and effort table, each `#[expect(...)]`, each changed snapshot, and each deviation. Otherwise the pull request body is null.

## Hard rules

- `AGENTS.md` is binding. Its human-owned files are those in section 1 and every path in `CODEOWNERS`. Make in them only the edits the plan's guarded-files section names.
- Never touch anything under `.github/`, `factory/` or `.cursor/`. If the plan asks for an edit there, stop.
- Never run `cargo insta accept` or `cargo insta review`, or set `INSTA_UPDATE` to anything but `no`. Never write or edit a `.snap` file by hand. Never commit a `.snap.new` file.
- Never delete a proptest regression file or remove a seed from one.
- Never raise a timeout or change a nextest profile. A Z3 test that times out is an encoding bug.
- Never weaken a lint, test, assertion or threshold to make a check pass. No `#[allow]`. Use `#[expect(..., reason = "...")]` only when nothing else works.
- No dependency the plan does not name.
- Stage files by name. Never `git add -A`, `git add .` or `git commit -a`.
- Push only `{{integrationBranch}}`. Never force-push or rewrite pushed history.
- Subagents may run in parallel only when each has its own worktree. Never two writers in one checkout.

## Don't

- Open a pull request or post a comment.
- Write a line that starts with an HTML comment.

## Output

End with exactly one fenced `json` block, and no text after it:

```json
{
  "kind": "integrate",
  "outcome": "pushed",
  "reason": "one or two sentences",
  "prBody": null
}
```

`outcome` is `pushed` or `stopped`. `prBody` is the pull request body when this is the last wave and the checks passed, otherwise null.
