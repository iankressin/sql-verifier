import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { basename, extname } from "node:path";
import { config } from "../src/config.js";
import { FactoryError } from "../src/errors.js";
import { filePlan, type GitHubApi } from "../src/github.js";
import { planSlug } from "../src/ref.js";

function gh(method: string, path: string, body?: unknown): { ok: boolean; status: number; data: unknown } {
  const args = ["api", "--method", method];
  if (body !== undefined) {
    args.push("--input", "-");
  }
  args.push(path);
  const result = spawnSync("gh", args, {
    encoding: "utf8",
    input: body === undefined ? undefined : JSON.stringify(body),
  });
  const raw = result.stdout.trim();
  let data: unknown = null;
  if (raw !== "") {
    try {
      data = JSON.parse(raw);
    } catch {
      data = raw;
    }
  }
  const status = result.status === 0 ? 200 : statusFrom(result.stderr);
  return { ok: result.status === 0, status, data };
}

function statusFrom(stderr: string): number {
  const match = /HTTP (\d{3})/.exec(stderr);
  const code = match?.[1];
  return code === undefined ? 1 : Number(code);
}

function objectOf(value: unknown, label: string): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new FactoryError(`${label} is not an object`);
  }
  return value as Record<string, unknown>;
}

function ghApi(): GitHubApi {
  const root = `repos/${config.owner}/${config.repo}`;
  const unsupported = async (): Promise<never> => {
    throw new FactoryError("file-plan does not use this GitHub call");
  };
  return {
    async searchOpenPlan(slug) {
      const found = gh(
        "GET",
        `search/issues?q=${encodeURIComponent(`repo:${config.owner}/${config.repo} is:pr is:open head:plan/${slug}`)}`,
      );
      if (!found.ok) {
        throw new FactoryError("the plan search failed");
      }
      const items = objectOf(found.data, "search").items;
      if (!Array.isArray(items) || items.length === 0) {
        return null;
      }
      const number = objectOf(items[0], "search item").number;
      return typeof number === "number" ? number : null;
    },
    listPlanPulls: unsupported,
    getPull: unsupported,
    listComments: unsupported,
    listFiles: unsupported,
    compare: unsupported,
    matchingRefs: unsupported,
    async branchSha(branch) {
      const found = gh("GET", `${root}/git/ref/heads/${branch}`);
      if (found.status === 404) {
        return null;
      }
      if (!found.ok) {
        throw new FactoryError(`the branch ${branch} could not be read`);
      }
      const sha = objectOf(objectOf(found.data, "ref").object, "ref object").sha;
      return typeof sha === "string" ? sha : null;
    },
    async mainSha() {
      const sha = await ghApi().branchSha("main");
      if (sha === null) {
        throw new FactoryError("main has no sha");
      }
      return sha;
    },
    permission: async () => "",
    async createComment(number, body) {
      const created = gh("POST", `${root}/issues/${number}/comments`, { body });
      if (!created.ok) {
        throw new FactoryError("the plan comment was not posted");
      }
    },
    async addLabel(number, label) {
      const created = gh("POST", `${root}/issues/${number}/labels`, { labels: [label] });
      if (!created.ok && created.status !== 422) {
        throw new FactoryError("the plan label was not added");
      }
    },
    removeLabel: async () => undefined,
    async createRef(branch, sha) {
      const created = gh("POST", `${root}/git/refs`, { ref: `refs/heads/${branch}`, sha });
      if (created.ok) {
        return "created";
      }
      if (created.status === 422) {
        return "exists";
      }
      throw new FactoryError(`the branch ${branch} was not created`);
    },
    async updateRef(branch, sha) {
      const updated = gh("PATCH", `${root}/git/refs/heads/${branch}`, { sha });
      if (!updated.ok) {
        throw new FactoryError(`the branch ${branch} was not updated`);
      }
    },
    async commitEmpty(parentSha, message) {
      const parent = gh("GET", `${root}/git/commits/${parentSha}`);
      if (!parent.ok) {
        throw new FactoryError("the parent commit could not be read");
      }
      const tree = objectOf(objectOf(parent.data, "commit").tree, "tree").sha;
      if (typeof tree !== "string") {
        throw new FactoryError("the parent commit has no tree");
      }
      const created = gh("POST", `${root}/git/commits`, { message, tree, parents: [parentSha] });
      if (!created.ok) {
        throw new FactoryError("the empty commit was not created");
      }
      const sha = objectOf(created.data, "commit").sha;
      if (typeof sha !== "string") {
        throw new FactoryError("the empty commit has no sha");
      }
      return sha;
    },
    async createPull(input) {
      const created = gh("POST", `${root}/pulls`, {
        title: input.title,
        head: input.head,
        base: "main",
        body: input.body,
        draft: input.draft,
      });
      if (!created.ok) {
        throw new FactoryError("the pull request was not created");
      }
      const pull = objectOf(created.data, "pull");
      if (typeof pull.number !== "number" || typeof pull.html_url !== "string") {
        throw new FactoryError("the pull request was not created");
      }
      return { number: pull.number, url: pull.html_url };
    },
    updateBody: async () => undefined,
    markReady: async () => undefined,
  };
}

const file = process.argv[2];
const slugArg = process.argv[3];
if (file === undefined) {
  throw new FactoryError("usage: file-plan <markdown> [slug]");
}
const slug = planSlug(slugArg ?? basename(file, extname(file)));
const markdown = readFileSync(file, "utf8");
const pull = await filePlan(ghApi(), markdown, slug, config);
process.stdout.write(`${pull.url}\n`);
