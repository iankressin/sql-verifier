import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const promptNames = [
  "plan-review",
  "graph",
  "task",
  "integrate",
  "pr-review",
  "rework",
] as const;

export type PromptName = (typeof promptNames)[number];

const PLACEHOLDER = /\{\{([a-zA-Z0-9]+)\}\}/g;

function promptPath(name: PromptName): string {
  return fileURLToPath(new URL(`../prompts/${name}.md`, import.meta.url));
}

export function renderPrompt(name: PromptName, facts: Record<string, string>): string {
  const template = readFileSync(promptPath(name), "utf8");
  const names = new Set([...template.matchAll(PLACEHOLDER)].map((match) => match[1] ?? ""));
  for (const fact of names) {
    if (fact !== "" && facts[fact] === undefined) {
      throw new Error(`missing fact ${fact}`);
    }
  }
  let rendered = template;
  for (const [fact, value] of Object.entries(facts)) {
    rendered = rendered.replaceAll(`{{${fact}}}`, value);
  }
  for (const fact of names) {
    if (fact !== "" && rendered.includes(`{{${fact}}}`)) {
      throw new Error(`leftover placeholder ${fact}`);
    }
  }
  return rendered;
}
