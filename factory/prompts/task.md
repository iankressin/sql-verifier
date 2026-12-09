# Task {{taskId}}

Implement this one task on its own branch. No one watches this run. Finish with exactly one commit.

## Inputs

- Plan `{{planName}}`. This is attempt {{attempt}} of task {{taskId}}: {{title}}.
- Branch `{{branch}}`. Push only that branch.
- The factory has {{budgetMinutes}} minutes for the whole build. If the clock is already past that, stop.
- Checks command: `{{checksCommand}}`.
- The task text, then the whole plan.

{{taskBody}}

{{plan}}

## Do

1. Read `AGENTS.md` first.
2. When the attempt is greater than 1, read `git log --format='%h %s' origin/main..HEAD` on this branch before you change anything.
3. Run only the commands the task names. Add `--profile ci` to each `cargo nextest run`. Where the task says `just check`, run the checks command.
4. Finish with exactly one commit, `Task {{taskId}}: {{title}}`. `--allow-empty` is fine when the task changes no file.
5. On a stop, commit `Task {{taskId}} (incomplete): {{title}}` instead, with no `.snap.new` file.
6. Push `{{branch}}`. Never force-push.

## Hard rules

- `AGENTS.md` is binding. Its human-owned files are those in section 1 and every path in `CODEOWNERS`. Make in them only the edits the plan's guarded-files section names.
- Never touch anything under `.github/`, `factory/` or `.cursor/`. If the plan asks for an edit there, stop.
- Never run `cargo insta accept` or `cargo insta review`, or set `INSTA_UPDATE` to anything but `no`. Never write or edit a `.snap` file by hand. Never commit a `.snap.new` file.
- Never delete a proptest regression file or remove a seed from one.
- Never raise a timeout or change a nextest profile. A Z3 test that times out is an encoding bug.
- Never weaken a lint, test, assertion or threshold to make a check pass. No `#[allow]`. Use `#[expect(..., reason = "...")]` only when nothing else works.
- No dependency the plan does not name.
- Stage files by name. Never `git add -A`, `git add .` or `git commit -a`.
- Push only `{{branch}}`. Never force-push or rewrite pushed history.
- Inside this agent, subagents may run in parallel only when each has its own worktree. Never two writers in one checkout.

## Don't

- Open a pull request, post a comment, or push any other branch.
- Write a line that starts with an HTML comment.

## Output

End with exactly one fenced `json` block, and no text after it:

```json
{
  "kind": "task",
  "outcome": "done",
  "reason": "one or two sentences",
  "report": "the files you changed and the command output that matters"
}
```

`outcome` is `done` when the commit is pushed, otherwise `stopped`.
