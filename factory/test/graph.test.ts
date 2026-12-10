import { describe, expect, it } from "vitest";
import { config } from "../src/config.js";
import { doneTasks, formatGraph, parseGraph, readyTasks, type TaskGraph } from "../src/graph.js";
import { PLAN, graphTask } from "./helpers.js";

const models = config.taskModels;

function graph(tasks: TaskGraph["tasks"]): TaskGraph {
  return { planVersion: 1, tasks };
}

describe("graphs", () => {
  it("names both id lists when they differ", () => {
    const parsed = parseGraph(
      formatGraph(graph([graphTask(1, "One"), graphTask(4, "Two")])),
      PLAN,
      models,
    );
    expect("error" in parsed && parsed.error).toContain("1, 4");
    expect("error" in parsed && parsed.error).toContain("1, 2");
  });

  it("rejects a cycle", () => {
    const parsed = parseGraph(
      formatGraph(
        graph([
          { ...graphTask(1, "One"), dependsOn: [2] },
          { ...graphTask(2, "Two"), dependsOn: [1] },
        ]),
      ),
      PLAN,
      models,
    );
    expect("error" in parsed && parsed.error).toContain("1");
    expect("error" in parsed && parsed.error).toContain("2");
  });

  it("rejects an unknown dependency and a model outside the list", () => {
    const unknown = parseGraph(
      formatGraph(graph([{ ...graphTask(1, "One"), dependsOn: [9] }, graphTask(2, "Two")])),
      PLAN,
      models,
    );
    expect("error" in unknown && unknown.error).toContain("9");
    const model = parseGraph(
      formatGraph(graph([{ ...graphTask(1, "One"), model: "gpt" }, graphTask(2, "Two")])),
      PLAN,
      models,
    );
    expect("error" in model && model.error).toContain("gpt");
  });

  it("rejects an effort the model does not offer", () => {
    const parsed = parseGraph(
      formatGraph(graph([graphTask(1, "One"), graphTask(2, "Two")])).replace('"effort": "low"', '"effort": "max"'),
      PLAN,
      models,
    );
    expect("error" in parsed && parsed.error).toContain("task 1 has no effort");
  });

  it("rejects a title that does not match the heading", () => {
    const parsed = parseGraph(formatGraph(graph([graphTask(1, "Other"), graphTask(2, "Two")])), PLAN, models);
    expect("error" in parsed && parsed.error).toContain("title");
  });

  it("round-trips a graph", () => {
    const original = graph([graphTask(1, "One"), { ...graphTask(2, "Two"), dependsOn: [1] }]);
    const parsed = parseGraph(formatGraph(original), PLAN, models);
    expect(parsed).toEqual(original);
  });

  it("returns only the ready task when a dependency is still open", () => {
    const tasks = graph([
      graphTask(1, "One"),
      { ...graphTask(2, "Two"), dependsOn: [1] },
      { ...graphTask(3, "Three"), dependsOn: [2] },
    ]);
    const plan = `${PLAN}\n### Task 3: Three\n\nDo three.\n`;
    const parsed = parseGraph(formatGraph(tasks), plan, models);
    if ("error" in parsed) {
      throw new Error(parsed.error);
    }
    expect(readyTasks(parsed, new Set([1]), 3).map((task) => task.id)).toEqual([2]);
  });

  it("caps a wave at three tasks", () => {
    const tasks = [1, 2, 3, 4].map((id) => graphTask(id, `T${id}`));
    const plan = tasks.map((task) => `### Task ${task.id}: ${task.title}`).join("\n\n");
    const parsed = parseGraph(formatGraph(graph(tasks)), plan, models);
    if ("error" in parsed) {
      throw new Error(parsed.error);
    }
    expect(readyTasks(parsed, new Set(), 3).map((task) => task.id)).toEqual([1, 2, 3]);
  });

  it("does not treat an incomplete subject as done", () => {
    expect(doneTasks(["Task 1 (incomplete): One", "Task 2: Two"])).toEqual(new Set([2]));
  });
});
