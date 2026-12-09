import { githubChannel, type GitHubEventContext, type GitHubPullRequestEvent } from "@grok/agent-sdk/channels/github";
import tick from "../reminders/tick.js";
import { advance, createPorts } from "../../src/act.js";
import { config } from "../../src/config.js";
import { apiFromOctokit, createGitHub } from "../../src/github.js";
import { hostKv, launcherFor } from "../../src/live.js";
import { planNameFromBranch } from "../../src/ref.js";
import type { FactoryEvent } from "../../src/state.js";

function eventOf(pr: GitHubPullRequestEvent, senderCanWrite: boolean): FactoryEvent | null {
  if (pr.action === "labeled" && pr.label?.name !== undefined) {
    return { kind: "labeled", label: pr.label.name, senderCanWrite };
  }
  if (pr.action === "unlabeled" && pr.label?.name !== undefined) {
    return { kind: "unlabeled", label: pr.label.name, senderCanWrite };
  }
  if (
    pr.action === "opened" ||
    pr.action === "synchronize" ||
    pr.action === "reopened" ||
    pr.action === "ready_for_review" ||
    pr.action === "closed"
  ) {
    return { kind: "prChanged", sha: pr.headSha };
  }
  return null;
}

async function ensureTick(ctx: GitHubEventContext, name: string, number: number): Promise<void> {
  const reminders = ctx.host.reminders;
  if (reminders === undefined) {
    return;
  }
  const purpose = `factory-tick:${name}`;
  const armed = await reminders.list({ purpose, status: "armed" });
  if (armed.length > 0) {
    return;
  }
  await reminders.create({
    purpose,
    channelId: "github",
    continuationToken: `github-pr:${config.owner}/${config.repo}#${number}`,
    every: "2m",
    handler: tick,
    args: { name, number },
  });
}

export default githubChannel({
  botName: "factory",
  cursorAccount: { repos: [`${config.owner}/${config.repo}`], permissions: "contents-write" },
  onPullRequest: async (ctx, pr) => {
    const name = planNameFromBranch(pr.headRef);
    if (name === null) {
      return null;
    }
    const api = apiFromOctokit(await ctx.github.getOctokit(), config);
    const pull = await api.getPull(pr.number);
    if (pull.headRepo !== `${config.owner}/${config.repo}` || planNameFromBranch(pull.headRef) !== name) {
      return null;
    }
    const senderCanWrite =
      pr.action === "labeled" || pr.action === "unlabeled"
        ? ctx.senderLogin !== undefined && (await createGitHub(api, config).canWrite(ctx.senderLogin))
        : false;
    const event = eventOf(pr, senderCanWrite);
    if (event === null) {
      return null;
    }
    return {
      task: async () => {
        const running = await advance(name, event, createPorts({
          api,
          kv: hostKv(ctx.host.kv),
          launcher: launcherFor(ctx.host, name, pull.number, config),
          config,
        }));
        if (running) {
          await ensureTick(ctx, name, pull.number);
        }
      },
    };
  },
});
