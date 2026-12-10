# Factory

The factory builds a plan by launching one Cursor cloud agent per task. The triggering pull request has head branch and title `plan/<name>`. Task branches are `plan-tasks/<name>/task-K`. The integrator merges each wave into `plan/<name>`.

File a plan with:

```bash
cd factory
npm run file-plan -- ../docs/plan.md <slug>
```

That command creates branch `plan/<slug>` with an empty commit `Plan: <slug>`, opens a draft pull request titled `plan/<slug>`, posts any plan parts that do not fit in the body, and only then adds the label `factory:plan`. An open pull request that already uses that head is refused.

The GitHub channel handles `plan/<name>` events in code. It does not start a model turn. While a cloud agent is still running it arms a reminder, `factory-tick:<name>`, every 2 minutes, because a task push does not move the plan branch and a plan review does not push at all.

## Flow

1. A writer adds `factory:plan`. The factory removes that label and launches a plan review on `main`. The review posts considerations, a revised plan, and a task graph.
2. A revised plan with no graph gets a graph agent. A graph that does not match the plan headings is handed to the owner.
3. Ready tasks launch together, at most three. Each agent pushes only `plan-tasks/<name>/task-K` and ends with one commit, `Task K: <title>`. A stop commits `Task K (incomplete): <title>`.
4. When the wave is finished, an integrator merges the done task branches into `plan/<name>` and runs the checks. The last wave writes the pull request body.
5. When every task has a done commit, the factory marks the draft ready.
6. A pull-request review reads `git diff origin/main...HEAD`. Verdict `fix` starts a rework round on `plan/<name>`, up to three rounds. Verdict `pass` hands the pull request to the owner.

Adding `factory:plan` after a task, integrate, or rework agent exists hands the plan back. The plan is fixed once the build starts.

## Hand-offs

The factory comments `@iankressin`, adds `factory:needs-human`, and stops while that label is present. Remove the label to resume.

| When | What the owner sees |
| --- | --- |
| A plan review, graph, integrate, or rework agent fails | the agent run failed, with its URL |
| The graph does not match the plan | the parse error |
| `factory:plan` is added after the build has started | the plan is fixed once the build starts |
| A wave has a stopped task and nothing left to integrate | the stopped tasks |
| The first task is more than 360 minutes old and work remains | time budget spent |
| The pull request changes `.github/`, `factory/`, or `.cursor/` | the paths |
| The pull request conflicts with `main` | the pull request conflicts with main |
| Review verdict is `pass` | review passed; the pull request is ready for you |
| A rework comment names the same sha as the review | rework pushed no commits |
| A published result is `stopped`, or rework reaches round 3 | the agent's reason |

A resolved stop resumes the unfinished task as the next wave, attempt 2, on the branch that already exists. The factory does not delete that branch.

## Setup

Create the labels `factory:plan` and `factory:needs-human` on `iankressin/sqlws`. Install the Cursor GitHub App on that repository. After this pull request is merged, the repository owner deploys the agent from the repository root:

```bash
npx --yes @grok/agent-sdk@0.7.8 deploy \
  --dir . \
  --repo https://github.com/iankressin/sqlws \
  --ref main \
  --cursor-events-repo iankressin/sqlws \
  --team <id>
```

Hosting installs and serves `/workspace`, the clone root. `bot` is a symlink to `factory/bot`, and the root `package.json` installs `zod` and `@grok/agent-sdk` there. The channel sets `cursorAccount: true` and does not list repositories, so the health check does not mint a GitHub token. `checks: true` raises that lease to `contents-write`, which is what a push needs. Watched repositories come from `--cursor-events-repo`. No GitHub token is placed in a cloud agent's environment.

### Run it on a Linux server

The factory also runs as one container on an Ubuntu or Debian server. The server needs outbound internet access and no open ports. Run only one copy for a repository, or both act on the same pull request.

1. Run `factory/setup.sh` as root, or paste it as the server's first-boot script. It installs Git and Docker and clones this repository to `/opt/sqlws`.
2. On your own machine, sign in with `AGENT_SERVE_CONFIG_DIR=~/factory-login npx agent-sdk login` from `factory/`. Copy `credentials.json` from that folder to `/etc/factory/login/` on the server, owned by user id 1000 with mode 600.
3. Start it on the server, as root:

```bash
cd /opt/sqlws/factory
docker compose up -d --build
```

To update, run `git pull` and the same command again. The state volume survives updates.

The deploy, a live plan, and the environment image were not run here, so the image build time was not measured.

The judge model and every task model are `grok-4.7`, set in `src/config.ts`. The judge runs at effort `high`. The graph picks `low`, `medium`, `high` or `xhigh` for each task. The effort parameter sent to the API is `reasoning_effort`.

`botLogin` is `cursor[bot]`, the actor observed on this branch's CI. A factory write has not confirmed that login.

## Contract

Markers are HTML comments of the form `<!-- factory:<kind> <key>=<value>... -->`, closed by `<!-- factory:end -->` so GitHub's trailing-space trim cannot change the body. Parts carry `part=K/N` and stay within 60,000 bytes plus the marker. Kinds:

| Kind | Written by | Meaning |
| --- | --- | --- |
| `plan` | the author at `v=1`, then `cursor[bot]` at `v>=2` | the plan text |
| `considerations` | the bot | the public plan review |
| `graph` | the bot | the task graph for that plan version |
| `integrated` | the bot | wave `W` was merged |
| `review` | the bot | `sha` and verdict `fix` or `pass` |
| `rework` | the bot | `round` and the branch sha after the push |
| `handoff` | the bot | `key` of the hand-off |

Every bot comment also carries `key`, the same key the cloud agent was launched under. A plan body that is not `factory:plan v=1` is kept whole as plan version 1 when the author has collaborator permission `admin`, `maintain`, or `write`.

Agent ids are `bc-` plus a UUID v5 of that key. The same key launches the same id, and the API returns the existing agent on a repeat. Records live in host KV at `factory:plan:<name>:agents`. The Cloud Agents API has no tags, and this factory does not send any.

An agent result is one fenced `json` object:

- plan review: `outcome` `revised` or `stopped`, `reason`, `considerations`, `plan`, `graph`
- graph: `outcome` `derived` or `stopped`, `reason`, `graph`
- task: `outcome` `done` or `stopped`, `reason`, `report`
- integrate: `outcome` `pushed` or `stopped`, `reason`, `prBody`
- pull-request review: `verdict` `fix` or `pass`, `review`
- rework: `outcome` `pushed` or `stopped`, `reason`, `summary`

A graph task is `id`, `title`, `dependsOn`, `model`, and `effort`. The ids and titles must match the `### Task K:` headings outside code fences.

Checks are `just fmt-check lint docs policy && just test ci`. Each `cargo nextest run` in a task adds `--profile ci`.

## Platform facts

Checked on 9 December 2026 (America/Sao_Paulo), against `@grok/agent-sdk` 0.7.8 and the Cloud Agents API reference at `https://cursor.com/docs/cloud-agent/api/endpoints`. No spike deployment was created.

| # | Question | Answer | How it was checked |
| --- | --- | --- | --- |
| 1 | Does a deployed `githubChannel` receive `issues` labeled and unlabeled on non-PR issues, and `pull_request` opened, synchronize, reopened, ready_for_review and unlabeled? | Not live-tested. The channel subscribes to `issues` when `onIssue` is set, and always subscribes to `pull_request`. Those action names are in the channel types. The normalized issue event does not include the label name. The normalized pull request event does. | `dist/channels/github/events.js` (`onIssue` maps to `issues`). `GitHubIssueAction` and `GitHubPullRequestAction` in `dist/channels/github/types.d.ts`. `parseIssueEvent` in `github-channel.js` keeps the action and drops `payload.label`. |
| 2 | Do comments, labels, branches and pull requests the bot writes come from the Cursor GitHub App's account, not the owner's? | Not live-tested. No login was observed on a factory write. | `docs/guides/github.md`: `cursorAccount` reuses the Cursor GitHub connection and does not take a personal token. |
| 3 | Can bot code start a cloud agent on an existing named branch, pushing to that branch, with a chosen model and effort, a caller-chosen `agentId` and metadata tags, and then read its final message? | The launch, the branch, the model, the caller-chosen id, and the final message are in the API. Tags are not. This factory stores agents in host KV and addresses them by id. | Create an agent accepts `repos[].startingRef`, `workOnCurrentBranch` (true pushes to that ref), `model.id` plus `model.params`, and a caller-chosen `agentId` (`bc-<uuid>`, repeat is `409`). Get a run returns the final message as `result`. The create body has no tag or metadata field. List agents accepts `limit`, `cursor`, `prUrl` and `includeArchived` only. Same body in `launchBody` (`dist/extensions/cursor-cloud-agents/lib/backend.js`). |
| 4 | Can bot code read a login's collaborator permission? | Not executed. The channel's Octokit client can call `GET /repos/{owner}/{repo}/collaborators/{username}/permission`. | `docs/guides/github.md` (`ctx.github.getOctokit()`). GitHub's collaborator permission API. |
| 5 | Can a channel handler run code and return without starting a model turn? | Yes, in the SDK. Not exercised on a deployment. | A hook that returns `{ task }` runs host code and opens no chat session. `docs/guides/github.md`, section "Triage a failing check". `acknowledgeTask` in `github-channel.js`. |
| 6 | Can bot code list its cloud agents by tag, and learn when one finishes? | List by tag: no. Finish: `getCloudAgent` reads `result`. On Cursor hosting, `watchStops` can wake the launching conversation; a launch from the webhook task has no real session, so the 2-minute reminder is what this factory depends on. | List filters are the same as row 3. `docs/guides/cloud-agents.md`. `getCloudAgent` reads `result` after the stop. |
| 7 | What are the model ID for Grok 4.7 and the effort parameter's ID? | `grok-4.7`, with `reasoning_effort` set to `low`, `medium`, `high` or `xhigh`. | The Cursor model list, on 10 December 2026. |
| 8 | What are the largest prompt and the largest final message a cloud agent accepts? | No byte cap is published for `prompt.text` or for a run's `result`. Image inputs are capped at 5 images, 15 MB each. This is not a confirmed cap below 200 KB. | Create an agent request fields, same API reference. |
| 9 | What are the run-time limit of a cloud agent and the limit on agents at once? | No per-agent runtime or concurrency cap is published on Create an agent. The factory keeps 360 minutes and 3 task agents. | Same API reference. Hosting caps in `docs/reference/limits.md` are 20 deployments and 100 deploys a day, which are not agent-run caps. |
| 10 | Does an event the bot caused (its own label, push or pull request) reach the channel? | Not live-tested. The channel drops its own bot comments and any comment containing `<!-- agent-serve-github -->`. Labels, pushes and pull requests were not tried. The factory's own removal of `factory:plan` is safe either way: the review agent id already exists, so a second event does not launch another review. | `isGitHubAppBotAuthor` and `isIgnoredInboundComment` in `github-channel.js`. |

`CI / policy` fails on yanked `serde` 1.0.229, `serde_core` 1.0.229 and `serde_derive` 1.0.229. That failure is already on `main`. This branch does not change `Cargo.lock`.

The GitHub Actions factory under `.github/factory` and `.github/workflows/factory-*.yml` is still in place. `plan/<name>` pull requests do not match `factory/issue-*`, and `factory:plan` on a pull request does not match the issue-labeled workflow.
