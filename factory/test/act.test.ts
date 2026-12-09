import { describe, expect, it } from "vitest";
import { advance, type Ports } from "../src/act.js";
import { agentIdFor, createCloud, type CloudLauncher, type Kv } from "../src/cloud.js";
import { config } from "../src/config.js";
import type { GitHub } from "../src/github.js";
import type { PlanSnapshot } from "../src/state.js";
import { PARALLEL, graphComment, planSnapshot } from "./helpers.js";

function memory(): Kv {
  const data = new Map<string, unknown>();
  return {
    async get(key) {
      return data.get(key);
    },
    async put(key, value) {
      data.set(key, value);
    },
  };
}

function harness(options: {
  snapshot: PlanSnapshot;
  sticky?: boolean;
  results?: Record<string, string>;
}): { ports: Ports; posts: string[]; labels: string[]; order: string[] } {
  const posts: string[] = [];
  const labels = [...options.snapshot.labels];
  const order: string[] = [];
  const results = options.results ?? {};
  let draft = options.snapshot.pull.draft;
  const github: GitHub = {
    async loadPlan() {
      const extra = posts.map((body, index) => ({
        id: 100 + index,
        author: config.botLogin,
        body,
        createdAt: "2026-12-09T16:00:00.000Z",
      }));
      const comments = options.sticky ? options.snapshot.comments : [...options.snapshot.comments, ...extra];
      const nextLabels = options.sticky ? options.snapshot.labels : [...labels];
      return {
        ...options.snapshot,
        labels: nextLabels,
        comments,
        pull: { ...options.snapshot.pull, draft, labels: nextLabels, comments },
      };
    },
    async canWrite() {
      return true;
    },
    async postParts(_number, kind, attrs, text) {
      order.push(`post:${kind}`);
      posts.push(`<!-- factory:${kind} key=${attrs.key ?? ""} -->\n${text}\n<!-- factory:end -->`);
    },
    async addLabel(_number, label) {
      order.push(`label:${label}`);
      labels.push(label);
    },
    async removeLabel(_number, label) {
      order.push(`unlabel:${label}`);
      const index = labels.indexOf(label);
      if (index >= 0) {
        labels.splice(index, 1);
      }
    },
    async createBranch(branch) {
      order.push(`branch:${branch}`);
    },
    async branchHead() {
      return "reworksha";
    },
    async markReady() {
      order.push("ready");
      draft = false;
    },
    async updateBody() {
      order.push("body");
    },
    async handoff(_number, key, message) {
      order.push(`handoff:${key}`);
      posts.push(`<!-- factory:handoff key=${key} -->\n@iankressin\n\n${message}\n<!-- factory:end -->`);
      labels.push(config.labels.needsHuman);
    },
  };
  const launcher: CloudLauncher = {
    async launch(input) {
      order.push(`launch:${input.key}:${String(input.pushToStartingRef)}`);
      return { url: "https://cursor.com/agents/live" };
    },
    async get(agentId) {
      const result = results[agentId];
      if (result === undefined) {
        return { status: "running", url: "https://cursor.com/agents/live" };
      }
      return { status: "finished", result, url: "https://cursor.com/agents/live" };
    },
  };
  return {
    ports: {
      github,
      cloud: createCloud({ kv: memory(), launcher, now: () => options.snapshot.now }),
      now: () => options.snapshot.now,
      config,
    },
    posts,
    labels,
    order,
  };
}

async function seed(ports: Ports, key: string, kind: "planReview" | "rework" | "integrate" | "task", attempt: number, extra: { wave?: number; taskId?: number } = {}): Promise<void> {
  await ports.cloud.launch({
    key,
    kind,
    wave: extra.wave ?? null,
    taskId: extra.taskId ?? null,
    attempt,
    model: config.judgeModel,
    prompt: kind,
    startingRef: "main",
    pushToStartingRef: kind === "task" || kind === "rework" || kind === "integrate",
  });
}

function json(value: unknown): string {
  return ["```json", JSON.stringify(value), "```"].join("\n");
}

describe("advance", () => {
  it("stops when the plan is waiting", async () => {
    const { ports, posts, order } = harness({ snapshot: planSnapshot() });
    expect(await advance("demo", { kind: "tick" }, ports)).toBe(false);
    expect(posts).toEqual([]);
    expect(order).toEqual([]);
  });

  it("publishes one finished result at most five times when the comment is not visible", async () => {
    const key = "plan-demo:plan-review:v-1:attempt-1";
    const { ports, posts, order } = harness({
      snapshot: planSnapshot(),
      sticky: true,
      results: {
        [agentIdFor(key)]: json({
          outcome: "revised",
          reason: "tightened",
          considerations: "notes",
          plan: "# Demo\n\n### Task 1: One\n\nDo one.\n",
          graph: null,
        }),
      },
    });
    await seed(ports, key, "planReview", 1);
    posts.length = 0;
    order.length = 0;
    expect(await advance("demo", { kind: "tick" }, ports)).toBe(false);
    expect(posts.filter((body) => body.includes("factory:considerations"))).toHaveLength(5);
    expect(posts.filter((body) => body.includes("factory:plan"))).toHaveLength(5);
    expect(posts.every((body) => body.includes(`key=${key}`))).toBe(true);
  });

  it("posts considerations, the revised plan and the graph with the agent key", async () => {
    const key = "plan-demo:plan-review:v-1:attempt-1";
    const { ports, posts } = harness({
      snapshot: planSnapshot({ labels: [config.labels.needsHuman] }),
      results: {
        [agentIdFor(key)]: json({
          outcome: "revised",
          reason: "tightened",
          considerations: "notes",
          plan: "# Demo\n\n### Task 1: One\n\nDo one.\n\n### Task 2: Two\n\nDo two.\n",
          graph: {
            planVersion: 2,
            tasks: [
              { id: 1, title: "One", dependsOn: [], model: "claude-haiku-4-5", effort: "low" },
              { id: 2, title: "Two", dependsOn: [1], model: "claude-sonnet-5-5", effort: "medium" },
            ],
          },
        }),
      },
    });
    await seed(ports, key, "planReview", 1);
    posts.length = 0;
    await advance("demo", { kind: "tick" }, ports);
    expect(posts.some((body) => body.includes("factory:considerations") && body.includes(`key=${key}`))).toBe(true);
    expect(posts.some((body) => body.includes("factory:plan") && body.includes(`key=${key}`))).toBe(true);
    expect(posts.some((body) => body.includes("factory:graph") && body.includes(`key=${key}`))).toBe(true);
  });

  it("hands off rework round 3", async () => {
    const key = "plan-demo:rework:round-3";
    const { ports, posts, labels } = harness({
      snapshot: planSnapshot(),
      results: { [agentIdFor(key)]: json({ outcome: "pushed", reason: "fixed", summary: "Fixed the check" }) },
    });
    await seed(ports, key, "rework", 3);
    posts.length = 0;
    await advance("demo", { kind: "tick" }, ports);
    expect(posts.some((body) => body.includes("factory:rework") && body.includes(`key=${key}`))).toBe(true);
    expect(posts.some((body) => body.includes("factory:handoff") && body.includes(`key=${key}`))).toBe(true);
    expect(labels).toContain(config.labels.needsHuman);
  });

  it("posts an integrated marker for a pushed wave", async () => {
    const taskKey = "plan-demo:task:1:attempt-1";
    const runningKey = "plan-demo:task:2:attempt-1";
    const key = "plan-demo:integrate:wave-1:attempt-1";
    const { ports, posts } = harness({
      snapshot: planSnapshot({ comments: [graphComment()] }),
      results: {
        [agentIdFor(taskKey)]: json({ outcome: "done", reason: "done", report: "added" }),
        [agentIdFor(key)]: json({ outcome: "pushed", reason: "merged", prBody: null }),
      },
    });
    await seed(ports, taskKey, "task", 1, { wave: 1, taskId: 1 });
    await seed(ports, runningKey, "task", 1, { wave: 1, taskId: 2 });
    await seed(ports, key, "integrate", 1, { wave: 1 });
    posts.length = 0;
    await advance("demo", { kind: "tick" }, ports);
    expect(
      posts.some((body) => body.includes("factory:integrated") && body.includes(`key=${key}`) && body.includes("Merged tasks 1")),
    ).toBe(true);
  });

  it("creates task branches before launching them", async () => {
    const snapshot = planSnapshot({ comments: [graphComment(PARALLEL)] });
    const { ports, order } = harness({ snapshot });
    expect(await advance("demo", { kind: "tick" }, ports)).toBe(true);
    const branches = order.filter((entry) => entry.startsWith("branch:"));
    const firstLaunch = order.findIndex((entry) => entry.startsWith("launch:"));
    expect(branches).toEqual(["branch:plan/demo", "branch:plan-tasks/demo/task-1", "branch:plan-tasks/demo/task-2"]);
    expect(firstLaunch).toBe(branches.length);
    expect(order.filter((entry) => entry.startsWith("launch:")).every((entry) => entry.endsWith(":true"))).toBe(true);
  });
});
