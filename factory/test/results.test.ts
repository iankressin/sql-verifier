import { describe, expect, it } from "vitest";
import { parseResult } from "../src/results.js";

describe("results", () => {
  it("reads the last json block", () => {
    const message = ["```json", '{"verdict":"fix","review":"old"}', "```", "notes", "```json", '{"verdict":"pass","review":"new"}', "```"].join("\n");
    expect(parseResult("prReview", message)).toEqual({ kind: "prReview", verdict: "pass", review: "new" });
  });

  it("rejects a missing field", () => {
    const parsed = parseResult("prReview", "```json\n{\"verdict\":\"pass\"}\n```");
    expect("error" in parsed && parsed.error).toContain("review");
  });

  it("rejects a verdict other than fix or pass", () => {
    const parsed = parseResult("prReview", "```json\n{\"verdict\":\"maybe\",\"review\":\"x\"}\n```");
    expect("error" in parsed && parsed.error.length > 0).toBe(true);
  });
});
