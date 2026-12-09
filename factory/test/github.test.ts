import { describe, expect, it } from "vitest";
import { config } from "../src/config.js";
import { filePlan, createGitHub, type GitHubApi, type RawComment, type RawPull } from "../src/github.js";
import { formatParts } from "../src/markers.js";

function pull(patch: Partial<RawPull> = {}): RawPull {
  return {
    number: 7,
    title: "plan/demo",
    body: "# Demo\n",
    state: "open",
    merged: false,
    draft: true,
    nodeId: "PR_1",
    author: "iankressin",
    createdAt: "2026-12-09T12:00:00.000Z",
    labels: ["factory:plan"],
    headRef: "plan/demo",
    headSha: "headsha",
    headRepo: "iankressin/sqlws",
    baseSha: "mainsha",
    mergeable: true,
    url: "https://github.com/iankressin/sqlws/pull/7",
    ...patch,
  };
}

function api(seed: {
  pull?: RawPull;
  comments?: RawComment[];
  files?: string[];
  commits?: { sha: string; subject: string }[];
  refs?: { branch: string; sha: string }[];
  permission?: string;
  open?: number | null;
  branches?: Record<string, string | null>;
}): { api: GitHubApi; calls: string[]; comments: string[] } {
  const calls: string[] = [];
  const comments: string[] = [];
  const branches = { ...(seed.branches ?? {}) };
  const github: GitHubApi = {
    async searchOpenPlan() {
      calls.push("search");
      return seed.open ?? null;
    },
    async listPlanPulls() {
      return [seed.pull?.number ?? 7];
    },
    async getPull() {
      return seed.pull ?? pull();
    },
    async listComments() {
      return [
        ...(seed.comments ?? []),
        ...comments.map((body, index) => ({
          id: 100 + index,
          author: "cursor[bot]",
          body,
          createdAt: "2026-12-09T16:00:00.000Z",
        })),
      ];
    },
    async listFiles() {
      return seed.files ?? ["crates/frontend/src/span.rs"];
    },
    async compare() {
      return seed.commits ?? [{ sha: "headsha", subject: "Plan: demo" }];
    },
    async matchingRefs() {
      return seed.refs ?? [];
    },
    async branchSha(branch) {
      calls.push(`sha:${branch}`);
      if (Object.prototype.hasOwnProperty.call(branches, branch)) {
        return branches[branch] ?? null;
      }
      return branch === "main" ? "mainsha" : null;
    },
    async mainSha() {
      calls.push("main");
      return "mainsha";
    },
    async permission() {
      return seed.permission ?? "write";
    },
    async createComment(_number, body) {
      calls.push("comment");
      comments.push(body);
    },
    async addLabel(_number, label) {
      calls.push(`label:${label}`);
    },
    async removeLabel() {
      calls.push("unlabel");
    },
    async createRef(branch) {
      calls.push(`ref:${branch}`);
      if (branches[branch]) {
        return "exists";
      }
      branches[branch] = "mainsha";
      return "created";
    },
    async updateRef(branch, sha) {
      calls.push(`move:${branch}`);
      branches[branch] = sha;
    },
    async commitEmpty(_parent, message) {
      calls.push(`commit:${message}`);
      return "empty";
    },
    async createPull(input) {
      calls.push(`pull:${input.title}`);
      return { number: 7, url: "https://github.com/iankressin/sqlws/pull/7" };
    },
    async updateBody() {
      calls.push("body");
    },
    async markReady() {
      calls.push("ready");
    },
  };
  return { api: github, calls, comments };
}

describe("github", () => {
  it("loads the plan pull request", async () => {
    const comment = formatParts("plan", { v: "2" }, "revised")[0] ?? "";
    const { api: github } = api({
      comments: [{ id: 1, author: "cursor[bot]", body: comment, createdAt: "2026-12-09T13:00:00.000Z" }],
      refs: [{ branch: "plan-tasks/demo/task-3", sha: "tasksha" }],
      commits: [{ sha: "headsha", subject: "Task 1: One" }],
    });
    const loaded = await createGitHub(github, config).loadPlan("demo");
    expect(loaded?.number).toBe(7);
    expect(loaded?.labels).toEqual(["factory:plan"]);
    expect(loaded?.authorCanWrite).toBe(true);
    expect(loaded?.branch?.commitSubjects).toEqual(["Task 1: One"]);
    expect(loaded?.taskBranches[3]?.headSha).toBe("tasksha");
    expect(loaded?.pull.draft).toBe(true);
    expect(loaded?.comments).toHaveLength(1);
  });

  it("ignores a fork", async () => {
    const { api: github } = api({ pull: pull({ headRepo: "mallory/sqlws" }) });
    expect(await createGitHub(github, config).loadPlan("demo")).toBeNull();
  });

  it("posts one handoff per key", async () => {
    const { api: github, comments, calls } = api({});
    const client = createGitHub(github, config);
    await client.handoff(7, "plan-demo:handoff:conflict", "the pull request conflicts with main");
    await client.handoff(7, "plan-demo:handoff:conflict", "the pull request conflicts with main");
    expect(comments).toHaveLength(1);
    expect(comments[0]).toContain("key=plan-demo:handoff:conflict");
    expect(comments[0]).toContain("@iankressin");
    expect(calls.filter((call) => call.startsWith("label:"))).toEqual(["label:factory:needs-human"]);
  });

  it("leaves an existing branch where it is", async () => {
    const { api: github, calls } = api({ branches: { "plan/demo": "kept" } });
    await createGitHub(github, config).createBranch("plan/demo", "mainsha");
    expect(calls).toContain("ref:plan/demo");
    expect(calls.some((call) => call.startsWith("move:"))).toBe(false);
  });
});

describe("file-plan", () => {
  it("adds the label only after every part and refuses a duplicate head", async () => {
    const { api: github, calls, comments } = api({ open: null, branches: { main: "mainsha" } });
    const filed = await filePlan(github, "# Demo\n\n### Task 1: One\n", "demo", config);
    expect(filed.number).toBe(7);
    expect(calls.at(-1)).toBe("label:factory:plan");
    expect(calls.indexOf("pull:plan/demo")).toBeLessThan(calls.indexOf("label:factory:plan"));
    expect(calls).toContain("commit:Plan: demo");
    expect(comments).toEqual([]);
    const duplicate = api({ open: 8 });
    await expect(filePlan(duplicate.api, "# Demo\n", "demo", config)).rejects.toThrow(/#8/);
  });
});
