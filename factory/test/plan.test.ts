import { describe, expect, it } from "vitest";
import { config } from "../src/config.js";
import { latestPlan, trustedPlans } from "../src/plan.js";
import { marked, PLAN } from "./helpers.js";

const source = {
  author: "iankressin",
  authorCanWrite: true,
  createdAt: "2026-12-09T12:00:00.000Z",
};

describe("plans", () => {
  it("treats a body marked with another version as plan v1", () => {
    const body = "<!-- factory:plan v=3 part=1/1 -->\n" + PLAN + "<!-- factory:end -->";
    const plans = trustedPlans({ ...source, body, comments: [] }, config.botLogin);
    expect(plans.get(1)).toBe(body);
    expect(plans.has(3)).toBe(false);
  });

  it("ignores a later plan from anyone but the bot", () => {
    const mallory = marked("plan", { v: "2" }, "stolen", "mallory");
    const latest = latestPlan({ ...source, body: PLAN, comments: [mallory] }, config.botLogin);
    expect(latest).toEqual({ version: 1, text: PLAN });
  });

  it("ignores the body when the author cannot write", () => {
    const comment = marked("plan", { v: "1" }, "from the author", "iankressin");
    const latest = latestPlan(
      { ...source, authorCanWrite: false, body: PLAN, comments: [comment] },
      config.botLogin,
    );
    expect(latest).toBeNull();
  });

  it("joins the latest copy of a repeated part", () => {
    const older = marked("plan", { v: "2" }, "old plan", config.botLogin, "2026-12-09T13:00:00.000Z");
    const newer = marked("plan", { v: "2" }, "new plan", config.botLogin, "2026-12-09T14:00:00.000Z");
    const latest = latestPlan({ ...source, body: PLAN, comments: [older, newer] }, config.botLogin);
    expect(latest).toEqual({ version: 2, text: "new plan" });
  });
});
