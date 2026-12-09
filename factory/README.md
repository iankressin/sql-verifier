# Factory

This file records the platform facts from Task 1 of the Cursor factory plan.
The plan stops here. Tasks 2 through 10 were not started, and `src/config.ts`
was not filled.

Checked on 9 December 2026 (America/Sao_Paulo), against `@grok/agent-sdk`
0.7.8 and the Cloud Agents API reference at
`https://cursor.com/docs/cloud-agent/api/endpoints`. No spike deployment was
created, and the `factory-spike` label was not created. Question 3 is no from
the published create and list schemas, so a live channel could not add the
tags those schemas omit.

## Platform facts

| # | Question | Answer | How it was checked |
| --- | --- | --- | --- |
| 1 | Does a deployed `githubChannel` receive `issues` labeled and unlabeled on non-PR issues, and `pull_request` opened, synchronize, reopened, ready_for_review and unlabeled? | Not live-tested. The channel subscribes to `issues` when `onIssue` is set, and always subscribes to `pull_request`. Those action names are in the channel types. The normalized issue event does not include the label name. | `dist/channels/github/events.js` (`onIssue` maps to `issues`). `GitHubIssueAction` and `GitHubPullRequestAction` in `dist/channels/github/types.d.ts`. `parseIssueEvent` in `github-channel.js` keeps the action and drops `payload.label`. |
| 2 | Do comments, labels, branches and pull requests the bot writes come from the Cursor GitHub App's account, not the owner's? | Not live-tested. No login was observed. | `docs/guides/github.md`: `cursorAccount` reuses the Cursor GitHub connection and does not take a personal token. No write was performed. |
| 3 | Can bot code start a cloud agent on an existing named branch, pushing to that branch, with a chosen model and effort, a caller-chosen `agentId` and metadata tags, and then read its final message? | No. | Create an agent accepts `repos[].startingRef`, `workOnCurrentBranch` (true pushes to that ref), `model.id` plus `model.params`, and a caller-chosen `agentId` (`bc-<uuid>`, repeat is `409`). Get a run returns the final message as `result`. The create body has no tag or metadata field. List agents accepts `limit`, `cursor`, `prUrl` and `includeArchived` only. Same body in `launchBody` (`dist/extensions/cursor-cloud-agents/lib/backend.js`). |
| 4 | Can bot code read a login's collaborator permission? | Not executed. The channel's Octokit client can call `GET /repos/{owner}/{repo}/collaborators/{username}/permission`. | `docs/guides/github.md` (`ctx.github.getOctokit()`). GitHub's collaborator permission API. |
| 5 | Can a channel handler run code and return without starting a model turn? | Yes, in the SDK. Not exercised on a deployment. | A hook that returns `{ task }` runs host code and opens no chat session. `docs/guides/github.md`, section "Triage a failing check". `acknowledgeTask` in `github-channel.js`. |
| 6 | Can bot code list its cloud agents by tag, and learn when one finishes? | List by tag: no. Finish: yes on Cursor hosting, through a status webhook, without polling. | List filters are the same as row 3. `docs/guides/cloud-agents.md`: `watchStops` wakes the launching conversation when the run stops. `getCloudAgent` reads `result` after the stop. The plan's fallback, a wake every 2 minutes, is available if that webhook does not fire (`watching: false`). |
| 7 | What are the model IDs for Opus 5.5, Sonnet 5.5 and Haiku 5.5, and the effort parameter's ID? | Not retrieved. `GET /v1/models` is the source, and this environment has no Cursor API key. The published example ids are `composer-2` and `claude-4.6-sonnet-thinking`. Effort is a `model.params` entry; the docs describe it as reasoning effort and do not fix the parameter id. | Create an agent and List models, same API reference. |
| 8 | What are the largest prompt and the largest final message a cloud agent accepts? | No byte cap is published for `prompt.text` or for a run's `result`. Image inputs are capped at 5 images, 15 MB each. This is not a confirmed cap below 200 KB, so the plan's `factory-io/issue-N` fallback is not triggered. | Create an agent request fields, same API reference. |
| 9 | What are the run-time limit of a cloud agent and the limit on agents at once? | No per-agent runtime or concurrency cap is published on Create an agent. The plan's 360 minutes and 3 task agents were left as written. | Same API reference. Hosting caps in `docs/reference/limits.md` are 20 deployments and 100 deploys a day, which are not agent-run caps. |
| 10 | Does an event the bot caused (its own label, push or pull request) reach the channel? | Not live-tested. The channel drops its own bot comments and any comment containing `<!-- agent-serve-github -->`. Labels, pushes and pull requests were not tried. | `isGitHubAppBotAuthor` and `isIgnoredInboundComment` in `github-channel.js`. |

## Stop

Row 3 is no. The plan says to stop, report this table, and change nothing else.
No cloud agent was launched, no label was created, and the GitHub Actions
factory under `.github/` is unchanged.

`CI / policy` fails on yanked `serde` 1.0.229, `serde_core` 1.0.229 and
`serde_derive` 1.0.229. That failure is already on `main`. This branch does
not change `Cargo.lock`.
