import type { Effort } from "./config.js";

export interface GraphTask {
  id: number;
  title: string;
  dependsOn: number[];
  model: string;
  effort: Effort;
}

export interface TaskGraph {
  planVersion: number;
  tasks: GraphTask[];
}

export interface TaskHeading {
  id: number;
  title: string;
  line: number;
}

const EFFORTS: readonly Effort[] = ["low", "medium", "high", "xhigh", "max"];
const FENCE_PATTERN = /^\s*(```|~~~)/;
const TASK_HEADING = /^### Task (\d+): (.+)$/;

function linesOf(text: string): string[] {
  if (text === "") {
    return [];
  }
  const lines = text.split("\n");
  if (text.endsWith("\n")) {
    lines.pop();
  }
  return lines;
}

export function taskHeadings(planText: string): TaskHeading[] {
  const headings: TaskHeading[] = [];
  let inFence = false;
  linesOf(planText).forEach((line, index) => {
    if (FENCE_PATTERN.test(line)) {
      inFence = !inFence;
      return;
    }
    if (inFence) {
      return;
    }
    const match = TASK_HEADING.exec(line);
    const idText = match?.[1];
    const title = match?.[2];
    if (idText === undefined || title === undefined) {
      return;
    }
    headings.push({ id: Number(idText), title: title.trimEnd(), line: index });
  });
  return headings;
}

export function taskSection(planText: string, taskId: number): string {
  const headings = taskHeadings(planText);
  const heading = headings.find((item) => item.id === taskId);
  if (heading === undefined) {
    return "";
  }
  const lines = linesOf(planText);
  const next = headings.find((item) => item.line > heading.line);
  const end = next?.line ?? lines.length;
  return lines.slice(heading.line, end).join("\n");
}

function isEffort(value: string): value is Effort {
  return EFFORTS.some((effort) => effort === value);
}

function graphError(message: string): { error: string } {
  return { error: message };
}

export function formatGraph(graph: TaskGraph): string {
  const tasks = [...graph.tasks].sort((left, right) => left.id - right.id);
  const body = {
    planVersion: graph.planVersion,
    tasks: tasks.map((task) => ({
      id: task.id,
      title: task.title,
      dependsOn: [...task.dependsOn].sort((left, right) => left - right),
      model: task.model,
      effort: task.effort,
    })),
  };
  return "```json\n" + JSON.stringify(body, null, 2) + "\n```\n";
}

function readJson(markerText: string): unknown {
  const fences = [...markerText.matchAll(/```json\n([\s\S]*?)```/g)];
  const last = fences.at(-1)?.[1];
  const source = last ?? markerText.trim();
  return JSON.parse(source);
}

function cycleIds(tasks: GraphTask[]): number[] | null {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const color = new Map<number, "visiting" | "done">();
  const stack: number[] = [];
  const visit = (id: number): number[] | null => {
    const state = color.get(id);
    if (state === "done") {
      return null;
    }
    if (state === "visiting") {
      const start = stack.indexOf(id);
      return stack.slice(start);
    }
    color.set(id, "visiting");
    stack.push(id);
    for (const dependency of byId.get(id)?.dependsOn ?? []) {
      if (!byId.has(dependency)) {
        continue;
      }
      const found = visit(dependency);
      if (found !== null) {
        return found;
      }
    }
    stack.pop();
    color.set(id, "done");
    return null;
  };
  for (const task of tasks) {
    const found = visit(task.id);
    if (found !== null) {
      return found;
    }
  }
  return null;
}

export function parseGraph(
  markerText: string,
  planText: string,
  taskModels: readonly string[],
): TaskGraph | { error: string } {
  let parsed: unknown;
  try {
    parsed = readJson(markerText);
  } catch {
    return graphError("the graph is not json");
  }
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    return graphError("the graph is not an object");
  }
  const record = parsed as { planVersion?: unknown; tasks?: unknown };
  if (typeof record.planVersion !== "number" || !Number.isInteger(record.planVersion)) {
    return graphError("the graph has no plan version");
  }
  if (!Array.isArray(record.tasks)) {
    return graphError("the graph has no tasks");
  }
  const headings = taskHeadings(planText);
  const headingIds = headings.map((heading) => heading.id);
  const tasks: GraphTask[] = [];
  const seen = new Set<number>();
  for (const entry of record.tasks) {
    if (entry === null || typeof entry !== "object" || Array.isArray(entry)) {
      return graphError("a graph task is not an object");
    }
    const task = entry as {
      id?: unknown;
      title?: unknown;
      dependsOn?: unknown;
      model?: unknown;
      effort?: unknown;
    };
    if (typeof task.id !== "number" || !Number.isInteger(task.id)) {
      return graphError("a graph task has no id");
    }
    if (seen.has(task.id)) {
      return graphError(`task ${task.id} is repeated`);
    }
    seen.add(task.id);
    if (typeof task.title !== "string" || task.title === "") {
      return graphError(`task ${task.id} has no title`);
    }
    if (!Array.isArray(task.dependsOn) || task.dependsOn.some((id) => typeof id !== "number")) {
      return graphError(`task ${task.id} has no dependencies`);
    }
    if (typeof task.model !== "string") {
      return graphError(`task ${task.id} has no model`);
    }
    if (typeof task.effort !== "string" || !isEffort(task.effort)) {
      return graphError(`task ${task.id} has no effort`);
    }
    tasks.push({
      id: task.id,
      title: task.title,
      dependsOn: task.dependsOn,
      model: task.model,
      effort: task.effort,
    });
  }
  const ids = tasks.map((task) => task.id).sort((left, right) => left - right);
  const expected = [...headingIds].sort((left, right) => left - right);
  if (ids.join(",") !== expected.join(",")) {
    return graphError(`task ids ${ids.join(", ")} differ from the plan headings ${expected.join(", ")}`);
  }
  for (const task of tasks) {
    const heading = headings.find((item) => item.id === task.id);
    if (heading === undefined || heading.title !== task.title) {
      return graphError(`task ${task.id} title does not match the plan heading`);
    }
    if (!taskModels.includes(task.model)) {
      return graphError(`task ${task.id} model ${task.model} is outside the task models`);
    }
    for (const dependency of task.dependsOn) {
      if (!seen.has(dependency)) {
        return graphError(`task ${task.id} depends on unknown task ${dependency}`);
      }
    }
  }
  const cycle = cycleIds(tasks);
  if (cycle !== null) {
    return graphError(`cycle among tasks ${cycle.join(", ")}`);
  }
  return { planVersion: record.planVersion, tasks };
}

export function doneTasks(subjects: string[]): Set<number> {
  const done = new Set<number>();
  for (const subject of subjects) {
    const match = /^Task (\d+): /.exec(subject);
    const idText = match?.[1];
    if (idText !== undefined) {
      done.add(Number(idText));
    }
  }
  return done;
}

export function readyTasks(graph: TaskGraph, done: Set<number>, max: number): GraphTask[] {
  return graph.tasks
    .filter((task) => !done.has(task.id) && task.dependsOn.every((dependency) => done.has(dependency)))
    .sort((left, right) => left.id - right.id)
    .slice(0, max);
}
