# Graph

This plan was reviewed before the current factory. Read it and return a task graph. Change nothing in the plan.

## Inputs

- Plan `{{planName}}`, version {{planVersion}}.
- Task models, in order from smallest to largest: {{taskModels}}.
- The plan text follows.

{{plan}}

## Graph

One entry per `### Task K:` heading outside a code fence.

- `dependsOn` lists the tasks whose code it needs. Put tasks that edit the same file in sequence. Tasks in one crate may share a wave.
- `model` is one of {{taskModels}}. Use the smallest model for deletions, fixtures and other mechanical edits, the middle model for ordinary code and tests, and the largest model for Z3 encoding, lowering or SQL semantics.
- `effort` is `low`, `medium`, `high`, `xhigh` or `max`.
- `title` is the heading text after `### Task K: `.
- `planVersion` is {{planVersion}}.

## Don't

- Edit the repo, commit, push or run `gh`.
- Write a line that starts with an HTML comment.

## Output

End with exactly one fenced `json` block, and no text after it:

```json
{
  "kind": "graph",
  "outcome": "derived",
  "reason": "one sentence",
  "graph": {
    "planVersion": 2,
    "tasks": [
      { "id": 1, "title": "the heading title", "dependsOn": [], "model": "a model from the list", "effort": "low" }
    ]
  }
}
```

`outcome` is `derived` or `stopped`. Use `stopped`, with `graph` null, only when the plan has no task headings.
