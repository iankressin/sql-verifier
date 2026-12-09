import { describe, expect, it } from "vitest";
import { config } from "../src/config.js";
import { actionKey, decide, type Action, type PlanSnapshot } from "../src/state.js";
import { GRAPH, PARALLEL, PLAN, agent, graphComment, marked, planSnapshot, taskResult } from "./helpers.js";

const tick = { kind: "tick" } as const;

function keys(name: string, actions: Action[]): string[] {
  return actions.map((action) => actionKey(name, action));
}

function withGraph(patch: Parameters<typeof planSnapshot>[0] = {}, graph = GRAPH): PlanSnapshot {
  const comment = graphComment(graph);
  return planSnapshot({ comments: [comment], ...patch, pull: { comments: [comment], ...patch.pull } });
}

describe("decide", () => {
  it("is stable for a repeated event", () => {
    const snapshot = withGraph({}, PARALLEL);
    const first = decide(snapshot, tick, config);
    const second = decide(snapshot, tick, config);
    expect(second).toEqual(first);
    expect(keys(snapshot.name, second)).toEqual(keys(snapshot.name, first));
    expect(first[0]).toMatchObject({ kind: "runTasks", wave: 1 });
  });

  it("R1 waits when the sender cannot write", () => {
    const actions = decide(
      planSnapshot({ labels: [config.labels.plan] }),
      { kind: "labeled", label: config.labels.plan, senderCanWrite: false },
      config,
    );
    expect(actions).toEqual([{ kind: "wait", reason: "R1" }]);
  });

  it("R2 waits when the author cannot write, and a label does not start a review", () => {
    const actions = decide(
      planSnapshot({ authorCanWrite: false, labels: [config.labels.plan] }),
      { kind: "labeled", label: config.labels.plan, senderCanWrite: true },
      config,
    );
    expect(actions).toEqual([{ kind: "wait", reason: "R2" }]);
  });

  it("R3 publishes the oldest finished agent whose key is not on a comment", () => {
    const snapshot = planSnapshot({
      agents: [
        agent({
          key: "plan-demo:plan-review:v-1:attempt-1",
          kind: "planReview",
          result: { kind: "planReview", outcome: "stopped", reason: "no", considerations: "", plan: "", graph: null },
          createdAt: "2026-12-09T12:40:00.000Z",
        }),
      ],
    });
    expect(decide(snapshot, tick, config)).toEqual([{ kind: "publish", key: "plan-demo:plan-review:v-1:attempt-1" }]);
  });

  it("R4 waits for a human", () => {
    expect(decide(planSnapshot({ labels: [config.labels.needsHuman] }), tick, config)).toEqual([
      { kind: "wait", reason: "R4" },
    ]);
  });

  it("R5 waits while an agent is running", () => {
    const snapshot = planSnapshot({
      agents: [agent({ key: "plan-demo:task:1:attempt-1", kind: "task", status: "running", taskId: 1, wave: 1 })],
    });
    expect(decide(snapshot, tick, config)).toEqual([{ kind: "wait", reason: "R5" }]);
  });

  it("R6 hands a failed agent back with its own key", () => {
    const snapshot = planSnapshot({
      agents: [
        agent({
          key: "plan-demo:graph:v-2:attempt-1",
          kind: "graph",
          status: "failed",
          url: "https://cursor.com/agents/failed",
        }),
      ],
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      key: "plan-demo:graph:v-2:attempt-1",
      message: expect.stringContaining("the agent run failed"),
    });
  });

  it("R7 waits when the pull request is closed", () => {
    expect(decide(planSnapshot({ pull: { state: "closed" } }), tick, config)).toEqual([{ kind: "wait", reason: "R7" }]);
  });

  it("R8 reviews a labeled plan before the build starts", () => {
    const actions = decide(planSnapshot({ labels: [config.labels.plan] }), tick, config);
    expect(actions).toEqual([{ kind: "reviewPlan", version: 1, attempt: 1 }]);
  });

  it("R9 derives a graph for a revised plan", () => {
    const plan = marked("plan", { v: "2" }, PLAN);
    const snapshot = planSnapshot({ comments: [plan], labels: [] });
    expect(decide(snapshot, tick, config)).toEqual([{ kind: "deriveGraph", version: 2, attempt: 1 }]);
  });

  it("R10 hands off a graph that does not parse", () => {
    const plan = marked("plan", { v: "2" }, PLAN, config.botLogin, "2026-12-09T13:00:00.000Z");
    const graph = marked("graph", { v: "2" }, "not json", config.botLogin, "2026-12-09T13:05:00.000Z");
    const snapshot = planSnapshot({ comments: [plan, graph] });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      key: "plan-demo:handoff:graph-invalid",
    });
  });

  it("R11 hands off a plan label after the build has started", () => {
    const snapshot = planSnapshot({
      labels: [config.labels.plan],
      agents: [agent({ key: "plan-demo:task:1:attempt-1", kind: "task", taskId: 1, wave: 1, result: taskResult("done") })],
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      key: "plan-demo:handoff:plan-label-after-build",
    });
  });

  it("R12 integrates a finished wave", () => {
    const snapshot = withGraph({
      agents: [
        agent({
          key: "plan-demo:task:1:attempt-1",
          kind: "task",
          taskId: 1,
          wave: 1,
          result: taskResult("done"),
        }),
      ],
    });
    expect(decide(snapshot, tick, config)).toEqual([
      { kind: "integrate", wave: 1, taskIds: [1], last: false, attempt: 1 },
    ]);
  });

  it("R13 hands off a wave whose tasks stopped", () => {
    const snapshot = withGraph({
      agents: [
        agent({
          key: "plan-demo:task:1:attempt-1",
          kind: "task",
          taskId: 1,
          wave: 1,
          result: taskResult("stopped", "checks failed"),
        }),
      ],
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      key: "plan-demo:handoff:wave-1-stopped",
      message: expect.stringContaining("checks failed"),
    });
  });

  it("resumes the stopped task as the next wave once the handoff is resolved", () => {
    const handoff = marked("handoff", { key: "plan-demo:handoff:wave-1-stopped" }, "stopped");
    const snapshot = withGraph({
      comments: [graphComment(), handoff],
      branch: { headSha: "headsha", commitSubjects: ["Plan: demo", "Task 1: One"] },
      agents: [
        agent({
          key: "plan-demo:task:2:attempt-1",
          kind: "task",
          taskId: 2,
          wave: 1,
          attempt: 1,
          result: taskResult("stopped", "checks failed"),
        }),
      ],
    });
    const actions = decide(snapshot, tick, config);
    expect(actions[0]).toMatchObject({ kind: "runTasks", wave: 2 });
    if (actions[0]?.kind !== "runTasks") {
      return;
    }
    expect(actions[0].tasks.map((item) => [item.task.id, item.attempt])).toEqual([[2, 2]]);
  });

  it("does not mark a pull request ready when the graph has no tasks", () => {
    const comment = graphComment({ planVersion: 1, tasks: [] });
    const snapshot = planSnapshot({
      body: "# Demo\n\nNo tasks.\n",
      comments: [comment],
      pull: { draft: true, comments: [comment] },
    });
    expect(decide(snapshot, tick, config)).toEqual([{ kind: "wait", reason: "R23" }]);
  });

  it("R14 marks the pull request ready when every task is committed", () => {
    const snapshot = withGraph({
      branch: { headSha: "headsha", commitSubjects: ["Task 1: One", "Task 2: Two"] },
    });
    expect(decide(snapshot, tick, config)).toEqual([{ kind: "openPr", draft: false }]);
  });

  it("R15 hands off when the build budget is spent", () => {
    const handoff = marked("handoff", { key: "plan-demo:handoff:wave-1-stopped" }, "stopped");
    const snapshot = withGraph({
      comments: [graphComment(), handoff],
      agents: [
        agent({
          key: "plan-demo:task:1:attempt-1",
          kind: "task",
          taskId: 1,
          wave: 1,
          createdAt: "2026-12-09T10:00:00.000Z",
          result: taskResult("stopped", "slow"),
        }),
      ],
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      key: "plan-demo:handoff:time-budget",
      message: "time budget spent",
    });
  });

  it("R16 starts ready tasks and does that before a guarded-path handoff", () => {
    const snapshot = withGraph({ pull: { changedFiles: [".github/workflows/factory-ci.yml"] } }, PARALLEL);
    const actions = decide(snapshot, tick, config);
    expect(actions[0]).toMatchObject({ kind: "runTasks", wave: 1 });
  });

  it("R17 hands off a guarded path once no task is ready", () => {
    const snapshot = withGraph({
      pull: { draft: false, changedFiles: ["factory/src/act.ts"] },
      branch: { headSha: "headsha", commitSubjects: ["Task 1: One", "Task 2: Two"] },
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      key: "plan-demo:handoff:guarded-paths",
    });
  });

  it("R18 hands off a conflict", () => {
    const snapshot = withGraph({
      pull: { draft: false, mergeable: "conflicting" },
      branch: { headSha: "headsha", commitSubjects: ["Task 1: One", "Task 2: Two"] },
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({ kind: "handoff", key: "plan-demo:handoff:conflict" });
  });

  it("R21 hands off a passing review", () => {
    const review = marked("review", { sha: "headsha", verdict: "pass" }, "pass");
    const snapshot = withGraph({
      comments: [graphComment(), review],
      pull: { draft: false, comments: [graphComment(), review] },
      branch: { headSha: "headsha", commitSubjects: ["Task 1: One", "Task 2: Two"] },
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      message: expect.stringContaining("review passed"),
    });
  });

  it("R22 hands off a rework that pushed no commits", () => {
    const review = marked("review", { sha: "headsha", verdict: "fix" }, "fix", config.botLogin, "2026-12-09T14:00:00.000Z");
    const rework = marked("rework", { round: "1", sha: "headsha" }, "same", config.botLogin, "2026-12-09T15:00:00.000Z");
    const snapshot = withGraph({
      comments: [graphComment(), review, rework],
      pull: { draft: false },
      branch: { headSha: "headsha", commitSubjects: ["Task 1: One", "Task 2: Two"] },
    });
    expect(decide(snapshot, tick, config)[0]).toMatchObject({
      kind: "handoff",
      message: "rework pushed no commits",
    });
  });

  it("R20 starts rework for a fix verdict", () => {
    const review = marked("review", { sha: "headsha", verdict: "fix" }, "fix");
    const snapshot = withGraph({
      comments: [graphComment(), review],
      pull: { draft: false },
      branch: { headSha: "headsha", commitSubjects: ["Task 1: One", "Task 2: Two"] },
    });
    expect(decide(snapshot, tick, config)).toEqual([{ kind: "rework", round: 1, reviewSha: "headsha" }]);
  });

  it("reviews a new head and stops reviewing after three rounds", () => {
    const done = { branch: { headSha: "newsha", commitSubjects: ["Task 1: One", "Task 2: Two"] } };
    const previous = marked("rework", { round: "1", sha: "oldsha" }, "old");
    const fresh = withGraph({
      ...done,
      comments: [graphComment(), previous],
      pull: { draft: false, headSha: "newsha" },
    });
    expect(decide(fresh, { kind: "prChanged", sha: "newsha" }, config)).toEqual([
      { kind: "reviewPr", sha: "newsha", round: 1 },
    ]);
    const rounds = [1, 2, 3].map((round) =>
      marked("rework", { round: String(round), sha: "oldsha" }, `round ${round}`, config.botLogin, `2026-12-09T1${round}:00:00.000Z`),
    );
    const spent = withGraph({
      ...done,
      comments: [graphComment(), ...rounds],
      pull: { draft: false, headSha: "newsha" },
    });
    expect(decide(spent, tick, config)).toEqual([{ kind: "wait", reason: "R23" }]);
  });
});
