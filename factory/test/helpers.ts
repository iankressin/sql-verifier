import { config } from "../src/config.js";
import { formatGraph, type GraphTask, type TaskGraph } from "../src/graph.js";
import { formatParts } from "../src/markers.js";
import type { AgentResult } from "../src/results.js";
import type { AgentRecord, Comment, PlanSnapshot, PullSnapshot } from "../src/state.js";

export const PLAN = `# Demo

### Task 1: One

Do one.

### Task 2: Two

Do two.
`;

export const GRAPH: TaskGraph = {
  planVersion: 1,
  tasks: [
    { id: 1, title: "One", dependsOn: [], model: "claude-haiku-4-5", effort: "low" },
    { id: 2, title: "Two", dependsOn: [1], model: "claude-sonnet-5-5", effort: "medium" },
  ],
};

export const PARALLEL: TaskGraph = {
  planVersion: 1,
  tasks: [
    { id: 1, title: "One", dependsOn: [], model: "claude-haiku-4-5", effort: "low" },
    { id: 2, title: "Two", dependsOn: [], model: "claude-sonnet-5-5", effort: "medium" },
  ],
};

let nextId = 1;

export function marked(
  kind: string,
  attrs: Record<string, string>,
  text: string,
  author = config.botLogin,
  createdAt = "2026-12-09T13:00:00.000Z",
): Comment {
  const body = formatParts(kind, attrs, text)[0];
  if (body === undefined) {
    throw new Error("empty marker");
  }
  const comment = { id: nextId, author, body, createdAt };
  nextId += 1;
  return comment;
}

export function graphComment(graph: TaskGraph = GRAPH, version = graph.planVersion): Comment {
  return marked("graph", { v: String(version) }, formatGraph(graph));
}

export function planSnapshot(
  patch: Partial<Omit<PlanSnapshot, "pull">> & { pull?: Partial<PullSnapshot> } = {},
): PlanSnapshot {
  const { pull: pullPatch, ...rest } = patch;
  const comments = rest.comments ?? [];
  const labels = rest.labels ?? [];
  const pull: PullSnapshot = {
    number: rest.number ?? 7,
    state: "open",
    draft: true,
    headSha: "headsha",
    labels,
    changedFiles: [],
    mergeable: "clean",
    comments,
    ...pullPatch,
  };
  return {
    name: "demo",
    number: 7,
    title: "plan/demo",
    author: "iankressin",
    authorCanWrite: true,
    body: PLAN,
    createdAt: "2026-12-09T12:00:00.000Z",
    labels,
    comments,
    mainSha: "mainsha",
    branch: { headSha: "headsha", commitSubjects: ["Plan: demo"] },
    taskBranches: {},
    agents: [],
    now: "2026-12-09T18:00:00.000Z",
    ...rest,
    pull,
  };
}

export function agent(patch: Partial<AgentRecord> & Pick<AgentRecord, "key" | "kind">): AgentRecord {
  return {
    wave: null,
    taskId: null,
    attempt: 1,
    status: "finished",
    result: null,
    createdAt: "2026-12-09T12:30:00.000Z",
    url: "https://cursor.com/agents/example",
    ...patch,
  };
}

export function taskResult(outcome: "done" | "stopped", reason?: string): AgentResult {
  const text = reason ?? outcome;
  return { kind: "task", outcome, reason: text, report: text };
}

export function graphTask(id: number, title: string, dependsOn: number[] = []): GraphTask {
  return { id, title, dependsOn, model: "claude-haiku-4-5", effort: "low" };
}
