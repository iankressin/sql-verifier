# Pull request review

Review this factory pull request as if you had never seen it. Your verdict decides whether a rework agent changes the code or the owner gets the pull request.

## Inputs

- Plan `{{planName}}`, pull request #{{number}}, head `{{headSha}}`.
- Rework rounds already done: {{rounds}} of {{maxRounds}}.
- The diff is `git diff origin/main...HEAD` in your checkout. The plan and the earlier reviews follow.

{{plan}}

{{history}}

## Do

1. Read `AGENTS.md`, the plan, then the diff. Open the files around each hunk.
2. The diff builds each task the plan names, and nothing more. A missing task is must-fix. Work the plan does not ask for is should-fix.
3. Human-owned files are those in `AGENTS.md` section 1 and every path in `CODEOWNERS`. Each change to one must match the plan's guarded-files section. Any change under `.github/`, `factory/` or `.cursor/` is must-fix.
4. Check `AGENTS.md`: crate boundaries, no wildcard `_ =>` arm on a project enum, `BTreeMap` and `BTreeSet` only, no `.unwrap()`, `.expect()`, `panic!`, `todo!` or slice indexing outside `#[cfg(test)]`, typed `thiserror` errors, no `anyhow`, no `println!` or `eprintln!`, no `#[allow]`, no `unsafe`, no dependency the plan does not name, and the comment policy.
5. Check SQL semantics, lowering and Z3 encoding. `NULL = NULL` is UNKNOWN and `WHERE` drops UNKNOWN. Aggregates over no non-NULL rows, empty tables, bag semantics, and NULL padding in outer joins need a trace on a small example.
6. Each test must fail if the defect it claims to guard came back. A SQL-facing change needs cases for NULL values, empty tables and duplicate rows.
7. A committed `.snap.new` file is must-fix. A changed `.snap` must match what the plan says.
8. Check that each earlier must-fix and should-fix is fixed, or was declined for a reason you can show from the code.

You cannot run the checks. Read the code and the tests, and judge what they would catch. After {{maxRounds}} rework rounds the owner takes over, so raise everything you find now.

## Don't

- Edit, commit, push or run `gh`.
- Raise a style point `AGENTS.md` does not require.
- Write a line that starts with an HTML comment.

## Output

The review is public. One sentence on what the pull request does and your verdict, then numbered findings. Each finding has a severity, `path:line`, the evidence, and the concrete fix. `must-fix` is a wrong result, a broken `AGENTS.md` rule, an unapproved human-owned edit, or a task not built. `should-fix` is a smaller real defect. `note` is for the owner only.

End with exactly one fenced `json` block, and no text after it:

```json
{
  "kind": "prReview",
  "verdict": "pass",
  "review": "the public review"
}
```

`verdict` is `fix` if there is any must-fix or should-fix finding, otherwise `pass`.
