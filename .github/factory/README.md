# Factory

The factory turns an implementation plan into a reviewed pull request. Five tasks run on
GitHub Actions, and every agent run uses Claude Code with `--model claude-opus-5-5`.

```
file-plan ──► issue + factory:plan
  └─► plan review      posts considerations, then plan v(N+1)
  └─► build            branch factory/issue-N, just check, PR "Closes #N"
  └─► PR review        posts a review: verdict fix or pass
        fix  ─► rework  fixes what the review names, pushes ─► PR review again
        pass ─► hand-off
      after the 3rd rework round ─► hand-off
```

## Use it

```sh
python3 .github/factory/factory.py file-plan docs/superpowers/plans/<plan>.md
```

This files the plan as an issue titled `Plan: <file name>`, then adds `factory:plan`. A plan
longer than one GitHub comment goes in numbered parts. The script refuses if an open issue
already has that title.

From then on the factory runs by itself until it hands off. A hand-off is a comment that tags
the repository owner, plus the label `factory:needs-human`. While a pull request has that label,
no factory run touches it.

## Tasks

| Task | Workflow | Trigger | Writes |
| --- | --- | --- | --- |
| Plan review | `factory-plan.yml`, job `review` | `factory:plan` added to an issue whose author is `OWNER`, `MEMBER` or `COLLABORATOR` | Two issue comments: considerations, then the revised plan |
| Build | `factory-build.yml`, called by `factory-plan.yml` | Plan review posted a revised plan | Branch `factory/issue-N`, one commit per plan task, a pull request |
| PR review | `factory-pr-review.yml`, job `review` | A commit lands on a `factory/issue-N` pull request | One pull request comment with a verdict |
| Rework | `factory-rework.yml`, called by `factory-pr-review.yml` | PR review verdict `fix`, at most 3 rounds | Commits on the same branch, one pull request comment |

All runs on one issue and its pull request share the concurrency group `factory-factory/issue-N`.
A run waits for the one before it and never cancels it. GitHub keeps one waiting run per group,
so events that are not factory events (another label, a pull request from another branch) get a
group of their own and never displace a waiting factory run.

Build and rework run the checks as `just fmt-check lint docs policy && just test ci`: the recipes
of `just check`, with the nextest profile CI uses.

### Hand-offs

| When | Where |
| --- | --- |
| Plan review stops or fails | Issue |
| Build stops or fails | Pull request if one exists, else issue |
| PR review verdict `pass` | Pull request |
| PR review fails | Pull request |
| Rework round 3 pushed, or rework stops or fails | Pull request |
| Rework adds no commits, for example because it declined every finding | Pull request |
| A factory pull request changes a file under `.github/` | Pull request |
| After a build or rework push, the pull request conflicts with `main` (GitHub starts no workflow on it) | Pull request |
| `factory:plan` is added again after the build started | Pull request if one exists, else issue |

A stop fails its job. To resume, fix the cause, remove `factory:needs-human`, then use "Re-run
failed jobs" on that workflow run. The plan is fixed once the build starts: from then on, feedback
goes on the pull request.

## Setup

1. Install the Claude GitHub App on the repository. Pull requests and pushes made with its
   token start other workflows; ones made with the workflow's own `GITHUB_TOKEN` do not.
2. Add the secret `CLAUDE_CODE_OAUTH_TOKEN` (from `claude setup-token`).
3. Create the labels `factory:plan` and `factory:needs-human`.

## Permissions

Every agent run uses an explicit Claude Code permission mode, so its allow list is a hard limit:

| Task | Mode | Can write | Can run |
| --- | --- | --- | --- |
| Plan review | `default` | its two output files | read-only `git` |
| Build | `acceptEdits` | the workspace and the run directory | `just`, `cargo`, read-only `git`, `git add`, `git commit`, one exact `git push`, `gh pr create/edit/view/ready` |
| PR review | `default` | `review.md` | read-only `git` |
| Rework | `acceptEdits` | the workspace and the run directory | `just`, `cargo`, read-only `git`, `git add`, `git commit`, one exact `git push` |

The Claude GitHub App token cannot change files under `.github/workflows/`.

## Contract

Workflows and prompts depend on what follows. Change both together.

### Run directory

Each job works in `$RUNNER_TEMP/factory`. Claude reaches it through `--add-dir`.

| Path | Written by | Read by |
| --- | --- | --- |
| `src/.github/factory/` | Workflow, from `origin/main` | Every job: prompts and `factory.py` |
| `plan.md` | `factory.py read-plan` | Plan review, build, PR review, rework |
| `considerations.md`, `plan-next.md` | Plan review agent | `factory.py post-plan` |
| `pr-body.md` | Build agent | `gh pr create`, `gh pr edit` |
| `diff.patch` | Workflow | PR review agent |
| `history.md` | `factory.py history` | PR review agent, rework agent |
| `review.md` | PR review agent; then `factory.py latest-review` in rework | `factory.py post-review`; rework agent |
| `rework.md` | Rework agent | `factory.py post-rework` |

Prompts and `factory.py` always come from `main`, never from a pull request's branch.

### Comment markers

Each factory comment starts with one marker line. `factory.py` reads only markers whose author
it trusts. Each part it posts also ends with `<!-- factory:end -->`, so GitHub trimming trailing
whitespace cannot change a plan.

| Marker | Author it trusts |
| --- | --- |
| `<!-- factory:plan v=V part=K/N -->` | v=1: the issue's author, if `OWNER`, `MEMBER` or `COLLABORATOR`. v≥2: `github-actions[bot]` only |
| `<!-- factory:considerations v=V -->` | `github-actions[bot]` |
| `<!-- factory:review sha=SHA verdict=fix\|pass -->` | `github-actions[bot]` |
| `<!-- factory:rework round=R sha=SHA -->` | `github-actions[bot]` |
| `<!-- factory:handoff -->` | `github-actions[bot]` |

The issue body only ever counts as plan v=1: with no marker, or a marker for anything else, it is
part 1 of 1. A plan version is the parts of
that version joined in order; the marker line is not part of the plan.

### Structured output

Each agent run ends with JSON that matches the `--json-schema` in its workflow. Workflow steps
read it; no agent posts a comment itself.

| Task | Fields |
| --- | --- |
| Plan review | `outcome`: `revised` or `stopped`; `reason` |
| Build | `outcome`: `pr_opened` or `stopped`; `pr_number` (0 if none); `reason` |
| PR review | `verdict`: `fix` or `pass` |
| Rework | `outcome`: `pushed` or `stopped`; `reason` |
