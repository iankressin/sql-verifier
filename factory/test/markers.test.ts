import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { IncompleteParts } from "../src/errors.js";
import { byteLength, joinParts, parseMarked, splitText } from "../src/markers.js";
import { taskHeadings } from "../src/graph.js";

const fixture = readFileSync(new URL("./fixtures/plan-130k.md", import.meta.url), "utf8");

describe("markers", () => {
  it("splits the 130k plan and joins it back", () => {
    expect(byteLength(fixture)).toBeGreaterThanOrEqual(130_000);
    const parts = splitText(fixture);
    expect(parts.length).toBeGreaterThan(1);
    const joined = joinParts(parts.map((text, index) => ({ attrs: { part: `${index + 1}/${parts.length}` }, text })));
    expect(joined).toBe(fixture);
    for (const part of parts) {
      const fences = part.split("\n").filter((line) => line.startsWith("```"));
      expect(fences.length % 2).toBe(0);
      expect(byteLength(part.trimEnd())).toBeLessThanOrEqual(60_000 + 200);
    }
    expect(taskHeadings(fixture).map((heading) => heading.id)).toEqual([1, 2]);
  });

  it("drops a group that is missing a part", () => {
    expect(() =>
      joinParts([
        { attrs: { part: "1/3" }, text: "a" },
        { attrs: { part: "3/3" }, text: "c" },
      ]),
    ).toThrow(IncompleteParts);
  });

  it("keeps the latest copy of a repeated part", () => {
    const joined = joinParts([
      { attrs: { part: "1/1" }, text: "old", createdAt: "2026-12-09T12:00:00.000Z" },
      { attrs: { part: "1/1" }, text: "new", createdAt: "2026-12-09T13:00:00.000Z" },
    ]);
    expect(joined).toBe("new");
  });

  it("parses a marker and drops the end marker", () => {
    const parsed = parseMarked("<!-- factory:plan v=1 part=1/1 -->\nalpha  \n<!-- factory:end -->");
    expect(parsed?.attrs.v).toBe("1");
    expect(parsed?.text).toBe("alpha  \n");
  });
});
