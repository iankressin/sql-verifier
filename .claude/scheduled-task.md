# Scheduled task

The factory starts from a scheduled task in the owner's Claude account. Its settings do not sync with this repository. This file is the copy to restore them from. When it changes, update the task at [claude.ai/code/routines](https://claude.ai/code/routines) or with `/schedule update`.

| Setting | Value |
| --- | --- |
| Name | sqlws factory |
| Repository | `iankressin/sqlws` |
| Prompt | Use the factory skill to implement the pull request that started this run. |
| Trigger | GitHub event: pull request opened |
| Filters | Author is `iankressin`. Head branch starts with `plan/`. |
| Model | Opus 5.5 |
| Connectors | None |

The task starts one run when a pull request opens. To restart a run that stopped, open [claude.ai/code](https://claude.ai/code), choose the pull request's branch, and send: Use the factory skill to implement pull request #N.

A run uses the factory files on the pull request's own branch, so start each plan branch from an up-to-date `main`.
