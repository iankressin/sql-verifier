import { z } from "zod/v4";
import type { GraphTask, TaskGraph } from "./graph.js";

export type AgentKind = "planReview" | "graph" | "task" | "integrate" | "prReview" | "rework";

const effortSchema = z.enum(["low", "medium", "high", "xhigh", "max"]);

const graphTaskSchema = z.object({
  id: z.number().int().positive(),
  title: z.string().min(1),
  dependsOn: z.array(z.number().int().positive()),
  model: z.string().min(1),
  effort: effortSchema,
});

const graphSchema = z.object({
  planVersion: z.number().int().positive(),
  tasks: z.array(graphTaskSchema),
});

const planReviewSchema = z.object({
  kind: z.literal("planReview"),
  outcome: z.enum(["revised", "stopped"]),
  reason: z.string(),
  considerations: z.string(),
  plan: z.string(),
  graph: z.union([graphSchema, z.null()]),
});

const graphResultSchema = z.object({
  kind: z.literal("graph"),
  outcome: z.enum(["derived", "stopped"]),
  reason: z.string(),
  graph: z.union([graphSchema, z.null()]),
});

const taskResultSchema = z.object({
  kind: z.literal("task"),
  outcome: z.enum(["done", "stopped"]),
  reason: z.string(),
  report: z.string(),
});

const integrateResultSchema = z.object({
  kind: z.literal("integrate"),
  outcome: z.enum(["pushed", "stopped"]),
  reason: z.string(),
  prBody: z.union([z.string(), z.null()]),
});

const prReviewSchema = z.object({
  kind: z.literal("prReview"),
  verdict: z.enum(["fix", "pass"]),
  review: z.string(),
});

const reworkSchema = z.object({
  kind: z.literal("rework"),
  outcome: z.enum(["pushed", "stopped"]),
  reason: z.string(),
  summary: z.string(),
});

const resultSchema = z.discriminatedUnion("kind", [
  planReviewSchema,
  graphResultSchema,
  taskResultSchema,
  integrateResultSchema,
  prReviewSchema,
  reworkSchema,
]);

export type AgentResult = z.infer<typeof resultSchema>;

export type { GraphTask, TaskGraph };

function lastJson(message: string): string | null {
  const fences = [...message.matchAll(/```json\n([\s\S]*?)```/g)];
  return fences.at(-1)?.[1] ?? null;
}

export function parseResult(kind: AgentKind, finalMessage: string): AgentResult | { error: string } {
  const block = lastJson(finalMessage);
  if (block === null) {
    return { error: "the result has no json block" };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(block);
  } catch {
    return { error: "the result is not json" };
  }
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { error: "the result is not an object" };
  }
  const withKind = { kind, ...(parsed as Record<string, unknown>) };
  const result = resultSchema.safeParse(withKind);
  if (!result.success) {
    const issue = result.error.issues[0];
    const path = issue?.path.join(".") ?? "result";
    return { error: `${path} ${issue?.message ?? "is invalid"}` };
  }
  if (result.data.kind !== kind) {
    return { error: `the result kind is ${result.data.kind}` };
  }
  return result.data;
}

export function stoppedResult(kind: AgentKind, reason: string): AgentResult | null {
  if (kind === "planReview") {
    return { kind, outcome: "stopped", reason, considerations: "", plan: "", graph: null };
  }
  if (kind === "graph") {
    return { kind, outcome: "stopped", reason, graph: null };
  }
  if (kind === "task") {
    return { kind, outcome: "stopped", reason, report: "" };
  }
  if (kind === "integrate") {
    return { kind, outcome: "stopped", reason, prBody: null };
  }
  if (kind === "rework") {
    return { kind, outcome: "stopped", reason, summary: "" };
  }
  return null;
}
