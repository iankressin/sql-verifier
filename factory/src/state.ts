import type { Config } from "./config.js";
import { doneTasks, parseGraph, readyTasks, type GraphTask, type TaskGraph } from "./graph.js";
import { joinParts, parseMarked } from "./markers.js";
import { latestPlan } from "./plan.js";
import type { AgentKind, AgentResult } from "./results.js";
import { isGuardedPath } from "./ref.js";

export interface Comment {
  id: number;
  author: string;
  body: string;
  createdAt: string;
}

export interface BranchState {
  headSha: string;
  commitSubjects: string[];
}

export interface PullSnapshot {
  number: number;
  state: "open" | "closed" | "merged";
  draft: boolean;
  headSha: string;
  labels: string[];
  changedFiles: string[];
  mergeable: "clean" | "conflicting" | "unknown";
  comments: Comment[];
}

export interface AgentRecord {
  key: string;
  kind: AgentKind;
  wave: number | null;
  taskId: number | null;
  attempt: number;
  status: "running" | "finished" | "failed";
  result: AgentResult | null;
  createdAt: string;
  url: string;
}

export interface PlanSnapshot {
  name: string;
  number: number;
  title: string;
  author: string;
  authorCanWrite: boolean;
  body: string;
  createdAt: string;
  labels: string[];
  comments: Comment[];
  mainSha: string;
  branch: BranchState | null;
  taskBranches: Record<number, BranchState>;
  pull: PullSnapshot;
  agents: AgentRecord[];
  now: string;
}

export type FactoryEvent =
  | { kind: "labeled"; label: string; senderCanWrite: boolean }
  | { kind: "unlabeled"; label: string; senderCanWrite: boolean }
  | { kind: "prChanged"; sha: string }
  | { kind: "agentFinished"; key: string }
  | { kind: "tick" };

export type HandoffTarget = "pull";

export type Action =
  | { kind: "publish"; key: string }
  | { kind: "reviewPlan"; version: number; attempt: number }
  | { kind: "deriveGraph"; version: number; attempt: number }
  | { kind: "runTasks"; wave: number; baseSha: string; tasks: { task: GraphTask; attempt: number }[] }
  | { kind: "integrate"; wave: number; taskIds: number[]; last: boolean; attempt: number }
  | { kind: "openPr"; draft: boolean }
  | { kind: "reviewPr"; sha: string; round: number }
  | { kind: "rework"; round: number; reviewSha: string }
  | { kind: "handoff"; key: string; target: HandoffTarget; message: string }
  | { kind: "wait"; reason: string };

interface Rule {
  id: string;
  apply(snapshot: PlanSnapshot, event: FactoryEvent, config: Config): Action[] | null;
}

function wait(reason: string): Action[] {
  return [{ kind: "wait", reason }];
}

function handoff(name: string, suffix: string, message: string): Action[] {
  return [{ kind: "handoff", key: `plan-${name}:handoff:${suffix}`, target: "pull", message }];
}

function hasKey(comments: Comment[], key: string): boolean {
  return comments.some((comment) => parseMarked(comment.body)?.attrs.key === key);
}

function buildStarted(snapshot: PlanSnapshot): boolean {
  if (
    snapshot.agents.some(
      (agent) => agent.kind === "task" || agent.kind === "integrate" || agent.kind === "rework",
    )
  ) {
    return true;
  }
  return (snapshot.branch?.commitSubjects ?? []).some((subject) =>
    /^(?:Task \d+(?: \(incomplete\))?: |Integrate wave |Rework round )/.test(subject),
  );
}

function graphOf(
  snapshot: PlanSnapshot,
  config: Config,
  version: number,
  planText: string,
): TaskGraph | { error: string } | null {
  const parts = snapshot.comments.flatMap((comment) => {
    const parsed = parseMarked(comment.body);
    if (parsed === null || parsed.kind !== "graph" || comment.author !== config.botLogin) {
      return [];
    }
    if (Number(parsed.attrs.v ?? "0") !== version) {
      return [];
    }
    return [{ ...parsed, createdAt: comment.createdAt }];
  });
  if (parts.length === 0) {
    return null;
  }
  let text = "";
  try {
    text = joinParts(parts);
  } catch (error) {
    return { error: error instanceof Error ? error.message : "the graph parts are incomplete" };
  }
  return parseGraph(text, planText, config.taskModels);
}

function lastTaskWave(snapshot: PlanSnapshot): number | null {
  const waves = snapshot.agents.flatMap((agent) =>
    agent.kind === "task" && agent.wave !== null ? [agent.wave] : [],
  );
  if (waves.length === 0) {
    return null;
  }
  return Math.max(...waves);
}

function terminal(agent: AgentRecord): boolean {
  return agent.status === "finished" || agent.status === "failed";
}

function taskStopped(agent: AgentRecord): boolean {
  if (agent.status === "failed") {
    return true;
  }
  return agent.result?.kind === "task" && agent.result.outcome === "stopped";
}

function reviews(snapshot: PlanSnapshot, config: Config): { sha: string; verdict: "fix" | "pass"; createdAt: string }[] {
  const found: { sha: string; verdict: "fix" | "pass"; createdAt: string }[] = [];
  for (const comment of snapshot.comments) {
    const parsed = parseMarked(comment.body);
    if (parsed === null || parsed.kind !== "review" || comment.author !== config.botLogin) {
      continue;
    }
    const verdict = parsed.attrs.verdict;
    const sha = parsed.attrs.sha;
    if ((verdict === "fix" || verdict === "pass") && sha !== undefined) {
      found.push({ sha, verdict, createdAt: comment.createdAt });
    }
  }
  return found;
}

function reworks(snapshot: PlanSnapshot, config: Config): { round: number; sha: string; createdAt: string }[] {
  const found: { round: number; sha: string; createdAt: string }[] = [];
  for (const comment of snapshot.comments) {
    const parsed = parseMarked(comment.body);
    if (parsed === null || parsed.kind !== "rework" || comment.author !== config.botLogin) {
      continue;
    }
    const round = Number(parsed.attrs.round ?? "");
    const sha = parsed.attrs.sha;
    if (Number.isInteger(round) && sha !== undefined) {
      found.push({ round, sha, createdAt: comment.createdAt });
    }
  }
  return found;
}

function minutesBetween(earlier: string, later: string): number | null {
  const start = Date.parse(earlier);
  const end = Date.parse(later);
  if (Number.isNaN(start) || Number.isNaN(end)) {
    return null;
  }
  return (end - start) / 60_000;
}

const rules: Rule[] = [
  {
    id: "R1",
    apply(snapshot, event) {
      if ((event.kind === "labeled" || event.kind === "unlabeled") && !event.senderCanWrite) {
        return wait("R1");
      }
      return null;
    },
  },
  {
    id: "R2",
    apply(snapshot, _event, config) {
      if (latestPlan(snapshot, config.botLogin) === null) {
        return wait("R2");
      }
      return null;
    },
  },
  {
    id: "R3",
    apply(snapshot) {
      const pending = snapshot.agents
        .filter(
          (agent) =>
            agent.kind !== "task" &&
            agent.status === "finished" &&
            agent.result !== null &&
            !hasKey(snapshot.comments, agent.key),
        )
        .sort((left, right) => left.createdAt.localeCompare(right.createdAt));
      const agent = pending[0];
      if (agent === undefined) {
        return null;
      }
      return [{ kind: "publish", key: agent.key }];
    },
  },
  {
    id: "R4",
    apply(snapshot, _event, config) {
      if (snapshot.labels.includes(config.labels.needsHuman) || snapshot.pull.labels.includes(config.labels.needsHuman)) {
        return wait("R4");
      }
      return null;
    },
  },
  {
    id: "R5",
    apply(snapshot) {
      if (snapshot.agents.some((agent) => agent.status === "running")) {
        return wait("R5");
      }
      return null;
    },
  },
  {
    id: "R6",
    apply(snapshot) {
      const failed = snapshot.agents
        .filter((agent) => agent.kind !== "task" && agent.status === "failed")
        .sort((left, right) => left.createdAt.localeCompare(right.createdAt));
      const agent = failed.find((item) => !hasKey(snapshot.comments, item.key));
      if (agent === undefined) {
        return null;
      }
      const link = agent.url === "" ? "" : `\n${agent.url}`;
      return [{ kind: "handoff", key: agent.key, target: "pull", message: `the agent run failed${link}` }];
    },
  },
  {
    id: "R7",
    apply(snapshot) {
      if (snapshot.pull.state !== "open") {
        return wait("R7");
      }
      return null;
    },
  },
  {
    id: "R8",
    apply(snapshot, _event, config) {
      const plan = latestPlan(snapshot, config.botLogin);
      if (plan === null || buildStarted(snapshot) || !snapshot.labels.includes(config.labels.plan)) {
        return null;
      }
      const attempt =
        1 +
        snapshot.agents.filter((agent) => agent.kind === "planReview" && agent.key.includes(`:v-${plan.version}:`)).length;
      return [{ kind: "reviewPlan", version: plan.version, attempt }];
    },
  },
  {
    id: "R9",
    apply(snapshot, _event, config) {
      const plan = latestPlan(snapshot, config.botLogin);
      if (plan === null || plan.version < 2 || buildStarted(snapshot)) {
        return null;
      }
      if (graphOf(snapshot, config, plan.version, plan.text) !== null) {
        return null;
      }
      const attempt =
        1 + snapshot.agents.filter((agent) => agent.kind === "graph" && agent.key.includes(`:v-${plan.version}:`)).length;
      return [{ kind: "deriveGraph", version: plan.version, attempt }];
    },
  },
  {
    id: "R10",
    apply(snapshot, _event, config) {
      const plan = latestPlan(snapshot, config.botLogin);
      if (plan === null) {
        return null;
      }
      const graph = graphOf(snapshot, config, plan.version, plan.text);
      if (graph === null || !("error" in graph)) {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:graph-invalid`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      return [{ kind: "handoff", key, target: "pull", message: graph.error }];
    },
  },
  {
    id: "R11",
    apply(snapshot, _event, config) {
      if (!buildStarted(snapshot) || !snapshot.labels.includes(config.labels.plan)) {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:plan-label-after-build`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      return handoff(snapshot.name, "plan-label-after-build", "the plan is fixed once the build starts");
    },
  },
  {
    id: "R12",
    apply(snapshot, _event, config) {
      const wave = lastTaskWave(snapshot);
      if (wave === null) {
        return null;
      }
      const group = snapshot.agents.filter((agent) => agent.kind === "task" && agent.wave === wave);
      if (group.length === 0 || !group.every(terminal)) {
        return null;
      }
      const doneIds = group.flatMap((agent) =>
        agent.result?.kind === "task" && agent.result.outcome === "done" && agent.taskId !== null
          ? [agent.taskId]
          : [],
      );
      const pushed = snapshot.agents.some(
        (agent) =>
          agent.kind === "integrate" &&
          agent.wave === wave &&
          agent.result?.kind === "integrate" &&
          agent.result.outcome === "pushed",
      );
      if (doneIds.length === 0 || pushed) {
        return null;
      }
      const subjects = snapshot.branch?.commitSubjects ?? [];
      const integrated = new Set([...doneTasks(subjects), ...doneIds]);
      const plan = currentGraph(snapshot, config);
      const last = plan !== null && plan.tasks.every((task) => integrated.has(task.id));
      const attempt = 1 + snapshot.agents.filter((agent) => agent.kind === "integrate" && agent.wave === wave).length;
      return [{ kind: "integrate", wave, taskIds: [...doneIds].sort((left, right) => left - right), last, attempt }];
    },
  },
  {
    id: "R13",
    apply(snapshot) {
      const wave = lastTaskWave(snapshot);
      if (wave === null) {
        return null;
      }
      const group = snapshot.agents.filter((agent) => agent.kind === "task" && agent.wave === wave);
      if (group.length === 0 || !group.every(terminal)) {
        return null;
      }
      const doneIds = group.filter(
        (agent) => agent.result?.kind === "task" && agent.result.outcome === "done",
      );
      const pushed = snapshot.agents.some(
        (agent) =>
          agent.kind === "integrate" &&
          agent.wave === wave &&
          agent.result?.kind === "integrate" &&
          agent.result.outcome === "pushed",
      );
      const stopped = group.filter(taskStopped);
      if (!(pushed || doneIds.length === 0) || stopped.length === 0) {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:wave-${wave}-stopped`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      const lines = stopped.map((agent) => {
        const reason = agent.result?.kind === "task" ? agent.result.reason : "the agent run failed";
        return `task ${agent.taskId ?? "?"}: ${reason}`;
      });
      return [{ kind: "handoff", key, target: "pull", message: lines.join("\n") }];
    },
  },
  {
    id: "R14",
    apply(snapshot, _event, config) {
      const graph = currentGraph(snapshot, config);
      if (graph === null || graph.tasks.length === 0 || !snapshot.pull.draft) {
        return null;
      }
      const done = doneTasks(snapshot.branch?.commitSubjects ?? []);
      if (!graph.tasks.every((task) => done.has(task.id))) {
        return null;
      }
      return [{ kind: "openPr", draft: false }];
    },
  },
  {
    id: "R15",
    apply(snapshot, _event, config) {
      const graph = currentGraph(snapshot, config);
      if (graph === null) {
        return null;
      }
      const done = doneTasks(snapshot.branch?.commitSubjects ?? []);
      if (graph.tasks.every((task) => done.has(task.id))) {
        return null;
      }
      const first = snapshot.agents
        .filter((agent) => agent.kind === "task")
        .map((agent) => agent.createdAt)
        .sort()[0];
      if (first === undefined) {
        return null;
      }
      const elapsed = minutesBetween(first, snapshot.now);
      if (elapsed === null || elapsed <= config.buildBudgetMinutes) {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:time-budget`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      const actions: Action[] = [
        { kind: "handoff", key, target: "pull", message: "time budget spent" },
      ];
      if (snapshot.branch !== null && snapshot.branch.commitSubjects.length > 0 && snapshot.pull.state !== "open") {
        actions.push({ kind: "openPr", draft: true });
      }
      return actions;
    },
  },
  {
    id: "R16",
    apply(snapshot, _event, config) {
      const plan = latestPlan(snapshot, config.botLogin);
      if (plan === null) {
        return null;
      }
      const graph = graphOf(snapshot, config, plan.version, plan.text);
      if (graph === null || "error" in graph) {
        return null;
      }
      const done = doneTasks(snapshot.branch?.commitSubjects ?? []);
      const ready = readyTasks(graph, done, config.maxParallelTasks);
      if (ready.length === 0) {
        return null;
      }
      const wave = (lastTaskWave(snapshot) ?? 0) + 1;
      const baseSha = snapshot.branch?.headSha ?? snapshot.mainSha;
      return [
        {
          kind: "runTasks",
          wave,
          baseSha,
          tasks: ready.map((task) => ({
            task,
            attempt: 1 + snapshot.agents.filter((agent) => agent.kind === "task" && agent.taskId === task.id).length,
          })),
        },
      ];
    },
  },
  {
    id: "R17",
    apply(snapshot) {
      const guarded = snapshot.pull.changedFiles.filter(isGuardedPath);
      if (guarded.length === 0) {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:guarded-paths`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      return handoff(snapshot.name, "guarded-paths", `the pull request changes ${guarded.join(", ")}`);
    },
  },
  {
    id: "R18",
    apply(snapshot) {
      if (snapshot.pull.mergeable !== "conflicting") {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:conflict`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      return handoff(snapshot.name, "conflict", "the pull request conflicts with main");
    },
  },
  {
    id: "R21",
    apply(snapshot, _event, config) {
      const review = reviews(snapshot, config)
        .filter((item) => item.sha === snapshot.pull.headSha)
        .at(-1);
      if (review === undefined || review.verdict !== "pass") {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:review-passed:${review.sha}`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      return handoff(snapshot.name, `review-passed:${review.sha}`, "review passed; the pull request is ready for you");
    },
  },
  {
    id: "R22",
    apply(snapshot, _event, config) {
      const review = reviews(snapshot, config)
        .filter((item) => item.sha === snapshot.pull.headSha)
        .at(-1);
      const rework = reworks(snapshot, config)
        .sort((left, right) => left.createdAt.localeCompare(right.createdAt))
        .at(-1);
      if (review === undefined || rework === undefined || rework.createdAt <= review.createdAt || rework.sha !== review.sha) {
        return null;
      }
      const key = `plan-${snapshot.name}:handoff:rework-no-commits:${review.sha}`;
      if (hasKey(snapshot.comments, key)) {
        return null;
      }
      return handoff(snapshot.name, `rework-no-commits:${review.sha}`, "rework pushed no commits");
    },
  },
  {
    id: "R20",
    apply(snapshot, _event, config) {
      const review = reviews(snapshot, config)
        .filter((item) => item.sha === snapshot.pull.headSha)
        .at(-1);
      if (review === undefined || review.verdict !== "fix") {
        return null;
      }
      const answered = reworks(snapshot, config).some((rework) => rework.createdAt > review.createdAt);
      const rounds = new Set(reworks(snapshot, config).map((rework) => rework.round)).size;
      if (answered || rounds >= config.maxReworkRounds) {
        return null;
      }
      return [{ kind: "rework", round: rounds + 1, reviewSha: review.sha }];
    },
  },
  {
    id: "R19",
    apply(snapshot, _event, config) {
      if (snapshot.pull.draft) {
        return null;
      }
      const review = reviews(snapshot, config).find((item) => item.sha === snapshot.pull.headSha);
      const rounds = new Set(reworks(snapshot, config).map((rework) => rework.round)).size;
      if (review !== undefined || rounds >= config.maxReworkRounds) {
        return null;
      }
      return [{ kind: "reviewPr", sha: snapshot.pull.headSha, round: rounds }];
    },
  },
  {
    id: "R23",
    apply() {
      return wait("R23");
    },
  },
];

function currentGraph(snapshot: PlanSnapshot, config?: Config): TaskGraph | null {
  if (config === undefined) {
    return null;
  }
  const plan = latestPlan(snapshot, config.botLogin);
  if (plan === null) {
    return null;
  }
  const graph = graphOf(snapshot, config, plan.version, plan.text);
  if (graph === null || "error" in graph) {
    return null;
  }
  return graph;
}

export function decide(snapshot: PlanSnapshot, event: FactoryEvent, config: Config): Action[] {
  for (const rule of rules) {
    const actions = rule.apply(snapshot, event, config);
    if (actions !== null) {
      return actions;
    }
  }
  return wait("R23");
}

export function actionKey(name: string, action: Action): string {
  switch (action.kind) {
    case "publish":
    case "handoff":
      return action.key;
    case "wait":
      return `plan-${name}:wait:${action.reason}`;
    case "reviewPlan":
      return `plan-${name}:plan-review:v-${action.version}:attempt-${action.attempt}`;
    case "deriveGraph":
      return `plan-${name}:graph:v-${action.version}:attempt-${action.attempt}`;
    case "runTasks":
      return `plan-${name}:tasks:wave-${action.wave}`;
    case "integrate":
      return `plan-${name}:integrate:wave-${action.wave}:attempt-${action.attempt}`;
    case "openPr":
      return `plan-${name}:open-pr:${action.draft ? "draft" : "ready"}`;
    case "reviewPr":
      return `plan-${name}:review:sha-${action.sha}`;
    case "rework":
      return `plan-${name}:rework:round-${action.round}`;
  }
}

export function taskKey(name: string, taskId: number, attempt: number): string {
  return `plan-${name}:task:${taskId}:attempt-${attempt}`;
}
