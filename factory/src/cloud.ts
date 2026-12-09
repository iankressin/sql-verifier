import { createHash } from "node:crypto";
import type { Effort, ModelChoice } from "./config.js";
import { parseResult, stoppedResult, type AgentKind, type AgentResult } from "./results.js";
import type { AgentRecord } from "./state.js";

const NAMESPACE = Buffer.from("f47ac10b58cc4372a5670e02b2c3d479", "hex");

export function agentIdFor(key: string): string {
  const hash = createHash("sha1").update(NAMESPACE).update(key).digest();
  const bytes = Buffer.from(hash.subarray(0, 16));
  bytes[6] = ((bytes[6] ?? 0) & 0x0f) | 0x50;
  bytes[8] = ((bytes[8] ?? 0) & 0x3f) | 0x80;
  const hex = bytes.toString("hex");
  return `bc-${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export interface AgentSpec {
  key: string;
  kind: AgentKind;
  wave: number | null;
  taskId: number | null;
  attempt: number;
  model: ModelChoice;
  prompt: string;
  startingRef: string;
  pushToStartingRef: boolean;
}

export interface CloudLauncher {
  launch(input: {
    agentId: string;
    key: string;
    prompt: string;
    model: string;
    effort: Effort;
    startingRef: string;
    pushToStartingRef: boolean;
  }): Promise<{ url: string }>;
  get(agentId: string): Promise<{
    status: "running" | "finished" | "failed";
    result?: string;
    url: string;
  }>;
}

interface StoredAgent {
  key: string;
  kind: AgentKind;
  wave: number | null;
  taskId: number | null;
  attempt: number;
  agentId: string;
  createdAt: string;
  url: string;
}

export interface Kv {
  get(key: string): Promise<unknown>;
  put(key: string, value: StoredAgent[]): Promise<void>;
}

export interface Cloud {
  launch(spec: AgentSpec): Promise<void>;
  listAgents(name: string): Promise<AgentRecord[]>;
}

function storageKey(name: string): string {
  return `factory:plan:${name}:agents`;
}

function isKind(value: string): value is AgentKind {
  return (
    value === "planReview" ||
    value === "graph" ||
    value === "task" ||
    value === "integrate" ||
    value === "prReview" ||
    value === "rework"
  );
}

function readStored(value: unknown): StoredAgent[] {
  if (!Array.isArray(value)) {
    return [];
  }
  const stored: StoredAgent[] = [];
  for (const entry of value) {
    if (entry === null || typeof entry !== "object") {
      continue;
    }
    const record = entry as Partial<StoredAgent>;
    if (typeof record.key !== "string" || typeof record.kind !== "string" || !isKind(record.kind)) {
      continue;
    }
    if (typeof record.agentId !== "string" || typeof record.createdAt !== "string") {
      continue;
    }
    stored.push({
      key: record.key,
      kind: record.kind,
      wave: typeof record.wave === "number" ? record.wave : null,
      taskId: typeof record.taskId === "number" ? record.taskId : null,
      attempt: typeof record.attempt === "number" ? record.attempt : 1,
      agentId: record.agentId,
      createdAt: record.createdAt,
      url: typeof record.url === "string" ? record.url : "",
    });
  }
  return stored;
}

async function readAgents(kv: Kv, name: string): Promise<StoredAgent[]> {
  return readStored(await kv.get(storageKey(name)));
}

async function upsert(kv: Kv, name: string, agent: StoredAgent): Promise<void> {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    const all = await readAgents(kv, name);
    const next = [...all.filter((item) => item.key !== agent.key), agent];
    await kv.put(storageKey(name), next);
    const saved = await readAgents(kv, name);
    if (saved.some((item) => item.key === agent.key && item.agentId === agent.agentId)) {
      return;
    }
  }
}

function recordFrom(stored: StoredAgent, status: AgentRecord["status"], result: AgentResult | null, url: string): AgentRecord {
  return {
    key: stored.key,
    kind: stored.kind,
    wave: stored.wave,
    taskId: stored.taskId,
    attempt: stored.attempt,
    status,
    result,
    createdAt: stored.createdAt,
    url: url === "" ? stored.url : url,
  };
}

export function createCloud(options: { kv: Kv; launcher: CloudLauncher; now: () => string }): Cloud {
  const { kv, launcher, now } = options;
  return {
    async launch(spec) {
      const existing = await readAgents(kv, planNameFromKey(spec.key));
      if (existing.some((agent) => agent.key === spec.key)) {
        return;
      }
      const agentId = agentIdFor(spec.key);
      const launched = await launcher.launch({
        agentId,
        key: spec.key,
        prompt: spec.prompt,
        model: spec.model.model,
        effort: spec.model.effort,
        startingRef: spec.startingRef,
        pushToStartingRef: spec.pushToStartingRef,
      });
      await upsert(kv, planNameFromKey(spec.key), {
        key: spec.key,
        kind: spec.kind,
        wave: spec.wave,
        taskId: spec.taskId,
        attempt: spec.attempt,
        agentId,
        createdAt: now(),
        url: launched.url,
      });
    },
    async listAgents(name) {
      const stored = await readAgents(kv, name);
      const records: AgentRecord[] = [];
      for (const agent of stored) {
        try {
          const live = await launcher.get(agent.agentId);
          if (live.status === "running") {
            records.push(recordFrom(agent, "running", null, live.url));
            continue;
          }
          if (live.status === "failed" || live.result === undefined) {
            records.push(recordFrom(agent, "failed", null, live.url));
            continue;
          }
          const parsed = parseResult(agent.kind, live.result);
          if ("error" in parsed) {
            const stopped = stoppedResult(agent.kind, `the result could not be read: ${parsed.error}`);
            if (stopped === null) {
              records.push(recordFrom(agent, "failed", null, live.url));
            } else {
              records.push(recordFrom(agent, "finished", stopped, live.url));
            }
            continue;
          }
          records.push(recordFrom(agent, "finished", parsed, live.url));
        } catch {
          records.push(recordFrom(agent, "running", null, agent.url));
        }
      }
      return records;
    },
  };
}

function planNameFromKey(key: string): string {
  const match = /^plan-(.+?):/.exec(key);
  return match?.[1] ?? key;
}
