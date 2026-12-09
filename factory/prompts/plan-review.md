# Plan review

A build will implement this plan with no one watching. Code, not you, posts the comments and starts the tasks. Find everything that would make the build fail, guess, or break a repo rule, and fix it in the revised plan.

## Inputs

- Plan `{{planName}}`, version {{planVersion}}, on branch `{{branch}}`.
- The build has {{budgetMinutes}} minutes from the first task to the pull request.
- Task models, in order from smallest to largest: {{taskModels}}.
- Checks command: `{{checksCommand}}`.
- The plan text follows.

{{plan}}

## How the build reads the plan

- The pull request branch is `plan/<name>`. Task work goes to `plan-tasks/<name>/task-K`, one cloud agent and one machine per task. An integrator merges each wave into `plan/<name>` and runs the checks command.
- Tasks in one wave run at the same time. A task waits until every task it depends on has a commit `Task K: <title>` on the integration branch.
- Each task ends in one commit `Task K: <title>`, taken from the `### Task K: <title>` heading. A stop commits `Task K (incomplete): <title>` instead.
- Where the plan says `just check`, the build runs the checks command. It adds `--profile ci` to each `cargo nextest run`.
- It edits a human-owned file only as the plan's guarded-files section says. It never edits `.github/`, `factory/` or `.cursor/`.
- It cannot ask questions. It stops at each owner gate and at each changed snapshot. Tests run with `INSTA_UPDATE=no`.
- It ignores "REQUIRED SUB-SKILL" lines.

## Do

1. Read the whole plan, then `AGENTS.md`, then every file the plan names.
2. Check each claim against the code: paths, names of functions, types, tests and snapshots.
3. Check the plan against `AGENTS.md`: crate boundaries, no wildcard `_ =>` arm on a project enum, the comment policy, `BTreeMap` and `BTreeSet` only, typed `thiserror` errors, no panics outside tests, and tests for NULL values, empty tables and duplicate rows on every SQL-facing change.
4. Check guarded edits. Every edit the tasks make to a human-owned file must appear in the guarded-files section, with the exact edit.
5. Check the order. Each task ends with the checks command green, or the plan says why not.
6. Check snapshots. The plan names every snapshot that changes, and what changes.
7. Check that the builder never has to guess. Each task names its files, its tests, the commands to run and what they should print.
8. Estimate the time against {{budgetMinutes}} minutes. Past that, say so and cut the plan to a part that ends green.
9. Build the graph. One entry per `### Task K:` heading.
   - `dependsOn` lists the tasks whose code it needs. Put tasks that edit the same file in sequence. Tasks in one crate may share a wave.
   - `model` and `effort` come from {{taskModels}}. Use the smallest model for deletions, fixtures and other mechanical edits, the middle model for ordinary code and tests, and the largest model at `high` for Z3 encoding, lowering, SQL semantics, or what the plan's review focus names. Effort is `low`, `medium`, `high`, `xhigh` or `max`.

## Rules for the revised plan

- Never add a file or an edit to the guarded-files section, and never widen one. You may fix a stale line number when the edit stays the same.
- If the plan asks for an edit under `.github/`, `factory/` or `.cursor/`, take it out of the tasks and list it for the owner.
- Where the plan recommends an answer, write that answer into the plan. Where it does not, add a step that stops for the owner.
- Change only what a finding names.

## Don't

- Edit the repo, commit, push or run `gh`.
- Write a line that starts with an HTML comment. The factory adds markers.

## Output

End with exactly one fenced `json` block, and no text after it:

```json
{
  "kind": "planReview",
  "outcome": "revised",
  "reason": "one or two sentences",
  "considerations": "the public considerations",
  "plan": "the whole revised plan",
  "graph": {
    "planVersion": 2,
    "tasks": [
      { "id": 1, "title": "the heading title", "dependsOn": [], "model": "a model from the list", "effort": "low" }
    ]
  }
}
```

`outcome` is `revised` or `stopped`. Use `stopped` only when the plan is empty, is not a plan, or names code that does not exist on `main`. On a stop, `plan` is `""` and `graph` is null. `planVersion` in the graph is the reviewed version plus one. The considerations are public: one sentence on the plan's state, then findings with severity `must-fix`, `should-fix` or `note`, evidence as `path:line`, and what you changed.
