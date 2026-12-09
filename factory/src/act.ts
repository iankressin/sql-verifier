import type { Config } from "./config.js";
import type { Cloud } from "./cloud.js";
import { createCloud, type CloudLauncher, type Kv } from "./cloud.js";
import { createGitHub, type GitHub, type GitHubApi } from "./github.js";
import { formatGraph, taskSection } from "./graph.js";
import { latestPlan } from "./plan.js";
import { renderPrompt } from "./prompts.js";
import { planBranch, taskBranch } from "./ref.js";
import {
  actionKey,
  decide,
  taskKey,
  type Action,
  type AgentRecord,
  type FactoryEvent,
  type PlanSnapshot,
} from "./state.js";

export interface Ports {
  github: GitHub;
  cloud: Cloud;
  now: () => string;
  config: Config;
}

const ROUNDS = 5;

export function createPorts(options: {
  api: GitHubApi;
  kv: Kv;
  launcher: CloudLauncher;
  config: Config;
  now?: () => string;
}): Ports {
  const now = options.now ?? (() => new Date().toISOString());
  return {
    github: createGitHub(options.api, options.config),
    cloud: createCloud({ kv: options.kv, launcher: options.launcher, now }),
    now,
    config: options.config,
  };
}

async function load(name: string, ports: Ports): Promise<PlanSnapshot | null> {
  const loaded = await ports.github.loadPlan(name);
  if (loaded === null) {
    return null;
  }
  return { ...loaded, agents: await ports.cloud.listAgents(name), now: ports.now() };
}

function agentByKey(snapshot: PlanSnapshot, key: string): AgentRecord | undefined {
  return snapshot.agents.find((agent) => agent.key === key);
}

async function publish(snapshot: PlanSnapshot, agent: AgentRecord, ports: Ports): Promise<void> {
  const result = agent.result;
  if (result === null) {
    return;
  }
  const key = agent.key;
  if (result.kind === "planReview") {
    if (result.outcome === "stopped") {
      await ports.github.handoff(snapshot.number, key, result.reason);
      return;
    }
    const reviewed = Number(/:v-(\d+):/.exec(key)?.[1] ?? "0");
    const version = String(reviewed + 1);
    await ports.github.postParts(snapshot.number, "considerations", { v: version, key }, result.considerations);
    await ports.github.postParts(snapshot.number, "plan", { v: version, key }, result.plan);
    if (result.graph !== null) {
      await ports.github.postParts(snapshot.number, "graph", { v: version, key }, formatGraph(result.graph));
    }
    return;
  }
  if (result.kind === "graph") {
    if (result.outcome === "stopped" || result.graph === null) {
      await ports.github.handoff(snapshot.number, key, result.reason);
      return;
    }
    const version = /:v-(\d+):/.exec(key)?.[1] ?? String(result.graph.planVersion);
    await ports.github.postParts(snapshot.number, "graph", { v: version, key }, formatGraph(result.graph));
    return;
  }
  if (result.kind === "integrate") {
    if (result.outcome === "stopped") {
      await ports.github.handoff(snapshot.number, key, result.reason);
      return;
    }
    const merged = snapshot.agents
      .filter(
        (item) =>
          item.kind === "task" &&
          item.wave === agent.wave &&
          item.result?.kind === "task" &&
          item.result.outcome === "done" &&
          item.taskId !== null,
      )
      .map((item) => item.taskId)
      .join(", ");
    await ports.github.postParts(
      snapshot.number,
      "integrated",
      { wave: String(agent.wave ?? 0), key },
      `Merged tasks ${merged}.`,
    );
    return;
  }
  if (result.kind === "prReview") {
    const sha = key.split(":sha-")[1] ?? snapshot.pull.headSha;
    await ports.github.postParts(
      snapshot.number,
      "review",
      { sha, verdict: result.verdict, key },
      result.review,
    );
    return;
  }
  if (result.kind === "rework") {
    const sha = (await ports.github.branchHead(planBranch(snapshot.name))) ?? snapshot.pull.headSha;
    await ports.github.postParts(
      snapshot.number,
      "rework",
      { round: String(agent.attempt), sha, key },
      result.summary,
    );
    if (result.outcome === "stopped" || agent.attempt >= ports.config.maxReworkRounds) {
      await ports.github.handoff(snapshot.number, key, result.reason);
    }
  }
}

function planText(snapshot: PlanSnapshot, config: Config): string {
  return latestPlan(snapshot, config.botLogin)?.text ?? snapshot.body;
}

function history(snapshot: PlanSnapshot, config: Config): string {
  return snapshot.comments
    .flatMap((comment) => {
      if (comment.author !== config.botLogin) {
        return [];
      }
      const parsed = comment.body;
      if (!parsed.startsWith("<!-- factory:review ") && !parsed.startsWith("<!-- factory:rework ")) {
        return [];
      }
      return [comment.body];
    })
    .join("\n\n");
}

async function perform(snapshot: PlanSnapshot, action: Action, ports: Ports): Promise<void> {
  const { config } = ports;
  const text = planText(snapshot, config);
  const branch = planBranch(snapshot.name);
  if (action.kind === "reviewPlan") {
    await ports.github.removeLabel(snapshot.number, config.labels.plan);
    await ports.cloud.launch({
      key: actionKey(snapshot.name, action),
      kind: "planReview",
      wave: null,
      taskId: null,
      attempt: action.attempt,
      model: config.judgeModel,
      startingRef: "main",
      pushToStartingRef: false,
      prompt: renderPrompt("plan-review", {
        planName: snapshot.name,
        planVersion: String(action.version),
        budgetMinutes: String(config.buildBudgetMinutes),
        taskModels: config.taskModels.join(", "),
        checksCommand: config.checksCommand,
        branch,
        plan: text,
      }),
    });
    return;
  }
  if (action.kind === "deriveGraph") {
    await ports.cloud.launch({
      key: actionKey(snapshot.name, action),
      kind: "graph",
      wave: null,
      taskId: null,
      attempt: action.attempt,
      model: config.judgeModel,
      startingRef: "main",
      pushToStartingRef: false,
      prompt: renderPrompt("graph", {
        planName: snapshot.name,
        planVersion: String(action.version),
        taskModels: config.taskModels.join(", "),
        plan: text,
      }),
    });
    return;
  }
  if (action.kind === "runTasks") {
    await ports.github.createBranch(branch, action.baseSha);
    for (const item of action.tasks) {
      await ports.github.createBranch(taskBranch(snapshot.name, item.task.id), action.baseSha);
    }
    for (const item of action.tasks) {
      await ports.cloud.launch({
        key: taskKey(snapshot.name, item.task.id, item.attempt),
        kind: "task",
        wave: action.wave,
        taskId: item.task.id,
        attempt: item.attempt,
        model: { model: item.task.model, effort: item.task.effort },
        startingRef: taskBranch(snapshot.name, item.task.id),
        pushToStartingRef: true,
        prompt: renderPrompt("task", {
          planName: snapshot.name,
          taskId: String(item.task.id),
          title: item.task.title,
          attempt: String(item.attempt),
          branch: taskBranch(snapshot.name, item.task.id),
          checksCommand: config.checksCommand,
          budgetMinutes: String(config.buildBudgetMinutes),
          plan: text,
          taskBody: taskSection(text, item.task.id),
        }),
      });
    }
    return;
  }
  if (action.kind === "integrate") {
    const reports = action.taskIds
      .map((taskId) => {
        const agent = snapshot.agents
          .filter((item) => item.kind === "task" && item.taskId === taskId)
          .at(-1);
        const report = agent?.result?.kind === "task" ? agent.result.report : "";
        return `Task ${taskId} on ${taskBranch(snapshot.name, taskId)}\n${report}`;
      })
      .join("\n\n");
    await ports.cloud.launch({
      key: actionKey(snapshot.name, action),
      kind: "integrate",
      wave: action.wave,
      taskId: null,
      attempt: action.attempt,
      model: config.judgeModel,
      startingRef: branch,
      pushToStartingRef: true,
      prompt: renderPrompt("integrate", {
        planName: snapshot.name,
        wave: String(action.wave),
        last: String(action.last),
        integrationBranch: branch,
        taskBranches: action.taskIds.map((taskId) => taskBranch(snapshot.name, taskId)).join("\n"),
        reports,
        checksCommand: config.checksCommand,
        plan: text,
        graph: snapshot.comments.find((comment) => comment.body.includes("<!-- factory:graph "))?.body ?? "",
      }),
    });
    return;
  }
  if (action.kind === "openPr") {
    const integrated = [...snapshot.agents]
      .reverse()
      .find((agent) => agent.kind === "integrate" && agent.result?.kind === "integrate" && agent.result.prBody !== null);
    const prBody = integrated?.result?.kind === "integrate" ? integrated.result.prBody : null;
    const fallback = (snapshot.branch?.commitSubjects ?? []).map((subject) => `- ${subject}`).join("\n");
    const body = prBody ?? fallback;
    if (action.draft) {
      await ports.github.updateBody(snapshot.number, body);
      return;
    }
    await ports.github.markReady(snapshot.number, body);
    return;
  }
  if (action.kind === "reviewPr") {
    await ports.cloud.launch({
      key: actionKey(snapshot.name, action),
      kind: "prReview",
      wave: null,
      taskId: null,
      attempt: action.round,
      model: config.judgeModel,
      startingRef: action.sha,
      pushToStartingRef: false,
      prompt: renderPrompt("pr-review", {
        planName: snapshot.name,
        number: String(snapshot.number),
        headSha: action.sha,
        rounds: String(action.round),
        maxRounds: String(config.maxReworkRounds),
        plan: text,
        history: history(snapshot, config),
      }),
    });
    return;
  }
  if (action.kind === "rework") {
    await ports.cloud.launch({
      key: actionKey(snapshot.name, action),
      kind: "rework",
      wave: null,
      taskId: null,
      attempt: action.round,
      model: config.judgeModel,
      startingRef: branch,
      pushToStartingRef: true,
      prompt: renderPrompt("rework", {
        planName: snapshot.name,
        round: String(action.round),
        maxRounds: String(config.maxReworkRounds),
        number: String(snapshot.number),
        branch,
        checksCommand: config.checksCommand,
        plan: text,
        review: snapshot.comments
          .filter((comment) => comment.body.includes(`sha=${action.reviewSha}`))
          .map((comment) => comment.body)
          .at(-1) ?? "",
        history: history(snapshot, config),
      }),
    });
    return;
  }
  if (action.kind === "publish") {
    const agent = agentByKey(snapshot, action.key);
    if (agent !== undefined) {
      await publish(snapshot, agent, ports);
    }
    return;
  }
  if (action.kind === "handoff") {
    await ports.github.handoff(snapshot.number, action.key, action.message);
  }
}

export async function advance(name: string, event: FactoryEvent, ports: Ports): Promise<boolean> {
  for (let round = 0; round < ROUNDS; round += 1) {
    const snapshot = await load(name, ports);
    if (snapshot === null) {
      return false;
    }
    const actions = decide(snapshot, event, ports.config);
    if (actions.every((action) => action.kind === "wait")) {
      return snapshot.agents.some((agent) => agent.status === "running");
    }
    for (const action of actions) {
      if (action.kind !== "wait") {
        await perform(snapshot, action, ports);
      }
    }
  }
  const snapshot = await load(name, ports);
  return snapshot?.agents.some((agent) => agent.status === "running") ?? false;
}
