export type Effort = "low" | "medium" | "high" | "xhigh" | "max";

export interface ModelChoice {
  model: string;
  effort: Effort;
}

export interface Config {
  repo: string;
  owner: string;
  botLogin: string;
  labels: { plan: string; needsHuman: string };
  judgeModel: ModelChoice;
  taskModels: readonly string[];
  maxParallelTasks: number;
  maxReworkRounds: number;
  buildBudgetMinutes: number;
  maxPartBytes: number;
  checksCommand: string;
  effortParam: string;
}

export const config: Config = {
  repo: "sqlws",
  owner: "iankressin",
  botLogin: "cursor[bot]",
  labels: { plan: "factory:plan", needsHuman: "factory:needs-human" },
  judgeModel: { model: "claude-opus-5-5", effort: "high" },
  taskModels: ["claude-haiku-4-5", "claude-sonnet-5-5", "claude-opus-5-5"],
  maxParallelTasks: 3,
  maxReworkRounds: 3,
  buildBudgetMinutes: 360,
  maxPartBytes: 60_000,
  checksCommand: "just fmt-check lint docs policy && just test ci",
  effortParam: "reasoning_effort",
};
