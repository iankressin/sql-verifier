# Rework round {{round}}

Answer the review on the pull request's branch. Fix each must-fix and should-fix finding, or decline it with evidence when it is wrong. Then push.

## Inputs

- Plan `{{planName}}`, pull request #{{number}}, round {{round}} of {{maxRounds}}.
- Branch `{{branch}}`. Push only that branch.
- Checks command: `{{checksCommand}}`.
- The review, the earlier history, and the plan follow.

{{review}}

{{history}}

{{plan}}

## Do

1. Read `AGENTS.md`, the review, the history and the plan.
2. Take each must-fix and should-fix finding in order. Skip note findings. If the finding holds, fix it. If it is wrong, decline it with evidence: `path:line`, the plan's text, or an `AGENTS.md` rule.
3. You may hand a fix to a subagent only when that subagent has its own worktree. Never two writers in one checkout. Read `git diff` yourself before you keep its work.
4. Run each `cargo nextest run` you need with `--profile ci`. Then run `just fmt` and the checks command, up to 3 attempts.
5. Commit `Rework round {{round}}: <summary>` and push `{{branch}}`.

On round {{maxRounds}} the owner takes the pull request after this run. Your summary is the first thing they read.

## Stop

Stop when the checks still fail after 3 attempts, when a fix needs a human-owned file the plan's guarded-files section does not name, when a snapshot changes, or when you declined every finding and there is nothing to push.

## Hard rules

- Change nothing the review did not name.
- `AGENTS.md` is binding. Its human-owned files are those in section 1 and every path in `CODEOWNERS`. Make in them only the edits the plan's guarded-files section names.
- Never touch anything under `.github/`, `factory/` or `.cursor/`.
- Never run `cargo insta accept` or `cargo insta review`, or set `INSTA_UPDATE` to anything but `no`. Never write or edit a `.snap` file by hand. Never commit a `.snap.new` file.
- Never delete a proptest regression file or remove a seed from one.
- Never raise a timeout or change a nextest profile. A Z3 test that times out is an encoding bug.
- Never weaken a lint, test, assertion or threshold to make a check pass. No `#[allow]`. Use `#[expect(..., reason = "...")]` only when nothing else works.
- No dependency the plan does not name.
- Stage files by name. Never `git add -A`, `git add .` or `git commit -a`.
- Push only `{{branch}}`. Never force-push or rewrite pushed history.

## Don't

- Open a pull request or post a comment.
- Write a line that starts with an HTML comment.

## Output

End with exactly one fenced `json` block, and no text after it:

```json
{
  "kind": "rework",
  "outcome": "pushed",
  "reason": "one or two sentences",
  "summary": "one entry per finding: Fixed or Declined, with path:line"
}
```

`outcome` is `pushed` when you pushed a commit that passes the checks and every finding has an entry. Otherwise `stopped`.
