import { describe, expect, it } from "vitest";
import { agentIdFor, createCloud, type CloudLauncher, type Kv } from "../src/cloud.js";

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

describe("cloud agents", () => {
  it("derives a stable bc id per key", () => {
    const pattern = /^bc-[0-9a-f]{8}-[0-9a-f]{4}-5[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
    const first = agentIdFor("plan-demo:task:1:attempt-1");
    expect(agentIdFor("plan-demo:task:1:attempt-1")).toBe(first);
    expect(first).toMatch(pattern);
    expect(agentIdFor("plan-demo:task:2:attempt-1")).not.toBe(first);
  });

  it("does not launch a key twice and records push on task and plan review", async () => {
    const calls: { key: string; push: boolean }[] = [];
    const launcher: CloudLauncher = {
      async launch(input) {
        calls.push({ key: input.key, push: input.pushToStartingRef });
        return { url: "https://cursor.com/agents/one" };
      },
      async get() {
        return { status: "running", url: "https://cursor.com/agents/one" };
      },
    };
    const cloud = createCloud({ kv: memory(), launcher, now: () => "2026-12-09T12:00:00.000Z" });
    const task = {
      key: "plan-demo:task:1:attempt-1",
      kind: "task" as const,
      wave: 1,
      taskId: 1,
      attempt: 1,
      model: { model: "claude-haiku-4-5", effort: "low" as const },
      prompt: "task",
      startingRef: "plan-tasks/demo/task-1",
      pushToStartingRef: true,
    };
    await cloud.launch(task);
    await cloud.launch(task);
    await cloud.launch({
      ...task,
      key: "plan-demo:plan-review:v-1:attempt-1",
      kind: "planReview",
      wave: null,
      taskId: null,
      prompt: "review",
      startingRef: "main",
      pushToStartingRef: false,
    });
    expect(calls).toEqual([
      { key: "plan-demo:task:1:attempt-1", push: true },
      { key: "plan-demo:plan-review:v-1:attempt-1", push: false },
    ]);
  });

  it("turns a malformed plan review into a stopped result", async () => {
    const kv = memory();
    const launcher: CloudLauncher = {
      async launch() {
        return { url: "https://cursor.com/agents/bad" };
      },
      async get() {
        return { status: "finished", result: "```json\n{}\n```", url: "https://cursor.com/agents/bad" };
      },
    };
    const cloud = createCloud({ kv, launcher, now: () => "2026-12-09T12:00:00.000Z" });
    await cloud.launch({
      key: "plan-demo:plan-review:v-1:attempt-1",
      kind: "planReview",
      wave: null,
      taskId: null,
      attempt: 1,
      model: { model: "claude-opus-5-5", effort: "high" },
      prompt: "review",
      startingRef: "main",
      pushToStartingRef: false,
    });
    const [record] = await cloud.listAgents("demo");
    expect(record?.status).toBe("finished");
    expect(record?.result?.kind === "planReview" && record.result.outcome).toBe("stopped");
    expect(record?.result?.kind === "planReview" && record.result.reason).toContain("could not be read");
  });
});
