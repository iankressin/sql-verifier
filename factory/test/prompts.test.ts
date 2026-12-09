import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { promptNames, renderPrompt, type PromptName } from "../src/prompts.js";

function template(name: PromptName): string {
  return readFileSync(fileURLToPath(new URL(`../prompts/${name}.md`, import.meta.url)), "utf8");
}

describe("prompts", () => {
  it("renders every prompt and leaves no placeholder", () => {
    for (const name of promptNames) {
      const source = template(name);
      for (const line of source.split("\n")) {
        expect(line.startsWith("<!-- factory:")).toBe(false);
      }
      const names = [...source.matchAll(/\{\{([a-zA-Z0-9]+)\}\}/g)].map((match) => match[1] ?? "");
      const facts = Object.fromEntries(names.filter((fact) => fact !== "").map((fact) => [fact, "value"]));
      const rendered = renderPrompt(name, facts);
      expect(rendered).not.toContain("{{");
      for (const line of rendered.split("\n")) {
        expect(line.startsWith("<!-- factory:")).toBe(false);
      }
    }
  });

  it("throws when a fact is missing", () => {
    expect(() => renderPrompt("graph", { planName: "demo" })).toThrow(/missing fact/);
  });
});
