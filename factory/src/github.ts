import { config as defaultConfig, type Config } from "./config.js";
import { FactoryError } from "./errors.js";
import { formatMarker, formatParts, parseMarked } from "./markers.js";
import { planBranch, planNameFromBranch } from "./ref.js";
import type { BranchState, Comment, PlanSnapshot, PullSnapshot } from "./state.js";

export interface RawPull {
  number: number;
  title: string;
  body: string;
  state: "open" | "closed";
  merged: boolean;
  draft: boolean;
  nodeId: string;
  author: string;
  createdAt: string;
  labels: string[];
  headRef: string;
  headSha: string;
  headRepo: string;
  baseSha: string;
  mergeable: boolean | null;
  url: string;
}

export interface RawComment {
  id: number;
  author: string;
  body: string;
  createdAt: string;
}

export interface GitHubApi {
  searchOpenPlan(slug: string): Promise<number | null>;
  listPlanPulls(name: string): Promise<number[]>;
  getPull(number: number): Promise<RawPull>;
  listComments(number: number): Promise<RawComment[]>;
  listFiles(number: number): Promise<string[]>;
  compare(base: string, head: string): Promise<{ sha: string; subject: string }[]>;
  matchingRefs(prefix: string): Promise<{ branch: string; sha: string }[]>;
  branchSha(branch: string): Promise<string | null>;
  mainSha(): Promise<string>;
  permission(login: string): Promise<string>;
  createComment(number: number, body: string): Promise<void>;
  addLabel(number: number, label: string): Promise<void>;
  removeLabel(number: number, label: string): Promise<void>;
  createRef(branch: string, sha: string): Promise<"created" | "exists">;
  updateRef(branch: string, sha: string): Promise<void>;
  commitEmpty(parentSha: string, message: string): Promise<string>;
  createPull(input: { title: string; head: string; body: string; draft: boolean }): Promise<{ number: number; url: string }>;
  updateBody(number: number, body: string): Promise<void>;
  markReady(number: number): Promise<void>;
}

export interface GitHub {
  loadPlan(name: string): Promise<Omit<PlanSnapshot, "agents" | "now"> | null>;
  canWrite(login: string): Promise<boolean>;
  postParts(number: number, kind: string, attrs: Record<string, string>, text: string): Promise<void>;
  addLabel(number: number, label: string): Promise<void>;
  removeLabel(number: number, label: string): Promise<void>;
  createBranch(branch: string, sha: string): Promise<void>;
  branchHead(branch: string): Promise<string | null>;
  markReady(number: number, body: string): Promise<void>;
  updateBody(number: number, body: string): Promise<void>;
  handoff(number: number, key: string, message: string): Promise<void>;
}

const WRITE = new Set(["admin", "maintain", "write"]);

function pullState(pull: RawPull): PullSnapshot["state"] {
  if (pull.merged) {
    return "merged";
  }
  return pull.state;
}

function mergeableOf(value: boolean | null): PullSnapshot["mergeable"] {
  if (value === true) {
    return "clean";
  }
  if (value === false) {
    return "conflicting";
  }
  return "unknown";
}

function toComments(comments: RawComment[]): Comment[] {
  return comments.map((comment) => ({
    id: comment.id,
    author: comment.author,
    body: comment.body,
    createdAt: comment.createdAt,
  }));
}

async function branchState(api: GitHubApi, base: string, branch: string, sha: string): Promise<BranchState> {
  const commits = await api.compare(base, branch);
  return { headSha: sha, commitSubjects: commits.map((commit) => commit.subject) };
}

export function createGitHub(api: GitHubApi, appConfig: Config = defaultConfig): GitHub {
  return {
    async loadPlan(name) {
      const numbers = await api.listPlanPulls(name);
      const pulls: RawPull[] = [];
      for (const number of numbers) {
        pulls.push(await api.getPull(number));
      }
      const pull =
        pulls.find((item) => item.state === "open" && planNameFromBranch(item.headRef) === name) ??
        pulls.find((item) => planNameFromBranch(item.headRef) === name);
      if (pull === undefined || pull.headRepo !== `${appConfig.owner}/${appConfig.repo}`) {
        return null;
      }
      const permission = await api.permission(pull.author);
      const rawComments = await api.listComments(pull.number);
      const comments = toComments(rawComments);
      const changedFiles = await api.listFiles(pull.number);
      const branch = await branchState(api, "main", pull.headRef, pull.headSha);
      const refs = await api.matchingRefs(`heads/plan-tasks/${name}/`);
      const taskBranches: Record<number, BranchState> = {};
      for (const ref of refs) {
        const match = /\/task-(\d+)$/.exec(ref.branch);
        const idText = match?.[1];
        if (idText === undefined) {
          continue;
        }
        taskBranches[Number(idText)] = await branchState(api, "main", ref.branch, ref.sha);
      }
      const snapshotPull: PullSnapshot = {
        number: pull.number,
        state: pullState(pull),
        draft: pull.draft,
        headSha: pull.headSha,
        labels: pull.labels,
        changedFiles,
        mergeable: mergeableOf(pull.mergeable),
        comments,
      };
      return {
        name,
        number: pull.number,
        title: pull.title,
        author: pull.author,
        authorCanWrite: WRITE.has(permission),
        body: pull.body,
        createdAt: pull.createdAt,
        labels: pull.labels,
        comments,
        mainSha: pull.baseSha,
        branch,
        taskBranches,
        pull: snapshotPull,
      };
    },
    async canWrite(login) {
      return WRITE.has(await api.permission(login));
    },
    async postParts(number, kind, attrs, text) {
      for (const body of formatParts(kind, attrs, text, appConfig.maxPartBytes)) {
        await api.createComment(number, body);
      }
    },
    addLabel(number, label) {
      return api.addLabel(number, label);
    },
    removeLabel(number, label) {
      return api.removeLabel(number, label);
    },
    async createBranch(branch, sha) {
      await api.createRef(branch, sha);
    },
    branchHead(branch) {
      return api.branchSha(branch);
    },
    async markReady(number, body) {
      await api.updateBody(number, body);
      const pull = await api.getPull(number);
      if (pull.draft) {
        await api.markReady(number);
      }
    },
    updateBody(number, body) {
      return api.updateBody(number, body);
    },
    async handoff(number, key, message) {
      const comments = await api.listComments(number);
      if (
        comments.some((comment) => {
          const parsed = parseMarked(comment.body);
          return parsed?.kind === "handoff" && parsed.attrs.key === key;
        })
      ) {
        return;
      }
      const body = `${formatMarker("handoff", { key })}@${appConfig.owner}\n\n${message}\n`;
      await api.createComment(number, body);
      await api.addLabel(number, appConfig.labels.needsHuman);
    },
  };
}

export async function filePlan(api: GitHubApi, markdown: string, slug: string, appConfig: Config = defaultConfig): Promise<{ number: number; url: string }> {
  const existing = await api.searchOpenPlan(slug);
  if (existing !== null) {
    throw new FactoryError(`pull request #${existing} is already plan/${slug}`);
  }
  const branch = planBranch(slug);
  const main = await api.mainSha();
  const current = await api.branchSha(branch);
  if (current === null) {
    const created = await api.createRef(branch, main);
    if (created === "created") {
      const commit = await api.commitEmpty(main, `Plan: ${slug}`);
      await api.updateRef(branch, commit);
    }
  }
  const parts = formatParts("plan", { v: "1" }, markdown, appConfig.maxPartBytes);
  const first = parts[0];
  if (first === undefined) {
    throw new FactoryError("the plan is empty");
  }
  const pull = await api.createPull({
    title: `plan/${slug}`,
    head: branch,
    body: first,
    draft: true,
  });
  for (const body of parts.slice(1)) {
    await api.createComment(pull.number, body);
  }
  await api.addLabel(pull.number, appConfig.labels.plan);
  return pull;
}

interface OctokitLike {
  rest: {
    search: {
      issuesAndPullRequests(params: Record<string, unknown>): Promise<{ data: { items: { number?: number }[] } }>;
    };
    pulls: {
      list(params: Record<string, unknown>): Promise<{ data: unknown[] }>;
      get(params: Record<string, unknown>): Promise<{ data: unknown }>;
      create(params: Record<string, unknown>): Promise<{ data: { number?: number; html_url?: string } }>;
      update(params: Record<string, unknown>): Promise<{ data: unknown }>;
      listFiles(params: Record<string, unknown>): Promise<{ data: { filename?: string }[] }>;
    };
    issues: {
      listComments(params: Record<string, unknown>): Promise<{ data: unknown[] }>;
      createComment(params: Record<string, unknown>): Promise<{ data: unknown }>;
      addLabels(params: Record<string, unknown>): Promise<{ data: unknown }>;
      removeLabel(params: Record<string, unknown>): Promise<{ data: unknown }>;
    };
    repos: {
      compareCommitsWithBasehead(params: Record<string, unknown>): Promise<{
        data: { total_commits?: number; commits?: unknown[] };
      }>;
      getCollaboratorPermissionLevel(params: Record<string, unknown>): Promise<{ data: { permission?: string } }>;
    };
    git: {
      getRef(params: Record<string, unknown>): Promise<{ data: { object?: { sha?: string } } }>;
      createRef(params: Record<string, unknown>): Promise<{ data: unknown }>;
      updateRef(params: Record<string, unknown>): Promise<{ data: unknown }>;
      getCommit(params: Record<string, unknown>): Promise<{ data: { tree?: { sha?: string } } }>;
      createCommit(params: Record<string, unknown>): Promise<{ data: { sha?: string } }>;
      listMatchingRefs(params: Record<string, unknown>): Promise<{ data: unknown[] }>;
    };
  };
  graphql(query: string, params: Record<string, unknown>): Promise<unknown>;
}

function statusOf(error: unknown): number | null {
  if (typeof error === "object" && error !== null && "status" in error && typeof error.status === "number") {
    return error.status;
  }
  return null;
}

function record(value: unknown, label: string): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new FactoryError(`${label} is not an object`);
  }
  return value as Record<string, unknown>;
}

function text(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

function parsePull(value: unknown): RawPull {
  const pull = record(value, "pull");
  const user = record(pull.user, "pull user");
  if (pull.head === null || typeof pull.head !== "object") {
    throw new FactoryError("pull has no head");
  }
  const head = record(pull.head, "pull head");
  const base = record(pull.base, "pull base");
  const headRepo =
    head.repo === null || head.repo === undefined ? "" : text(record(head.repo, "pull head repo").full_name);
  const labels = Array.isArray(pull.labels)
    ? pull.labels.flatMap((label) => {
        if (label === null || typeof label !== "object") {
          return [];
        }
        const name = text((label as { name?: unknown }).name);
        return name === "" ? [] : [name];
      })
    : [];
  const state = pull.state === "closed" ? "closed" : "open";
  return {
    number: typeof pull.number === "number" ? pull.number : 0,
    title: text(pull.title),
    body: text(pull.body),
    state,
    merged: pull.merged === true,
    draft: pull.draft === true,
    nodeId: text(pull.node_id),
    author: text(user.login),
    createdAt: text(pull.created_at),
    labels,
    headRef: text(head.ref),
    headSha: text(head.sha),
    headRepo,
    baseSha: text(base.sha),
    mergeable: typeof pull.mergeable === "boolean" ? pull.mergeable : null,
    url: text(pull.html_url),
  };
}

function parseComment(value: unknown): RawComment {
  const comment = record(value, "comment");
  const user = record(comment.user, "comment user");
  return {
    id: typeof comment.id === "number" ? comment.id : 0,
    author: text(user.login),
    body: text(comment.body),
    createdAt: text(comment.created_at),
  };
}

export function apiFromOctokit(client: unknown, appConfig: Config = defaultConfig): GitHubApi {
  return octokitApi(client as OctokitLike, appConfig);
}

export function octokitApi(octokit: OctokitLike, appConfig: Config = defaultConfig): GitHubApi {
  const owner = appConfig.owner;
  const repo = appConfig.repo;
  return {
    async searchOpenPlan(slug) {
      const found = await octokit.rest.search.issuesAndPullRequests({
        q: `repo:${owner}/${repo} is:pr is:open head:plan/${slug}`,
      });
      const number = found.data.items[0]?.number;
      return typeof number === "number" ? number : null;
    },
    async listPlanPulls(name) {
      const listed = await octokit.rest.pulls.list({
        owner,
        repo,
        head: `${owner}:${planBranch(name)}`,
        state: "all",
        per_page: 20,
      });
      return listed.data.flatMap((entry) => {
        const number = record(entry, "pull").number;
        return typeof number === "number" ? [number] : [];
      });
    },
    async getPull(number) {
      const found = await octokit.rest.pulls.get({ owner, repo, pull_number: number });
      return parsePull(found.data);
    },
    async listComments(number) {
      const comments: RawComment[] = [];
      for (let page = 1; page < 20; page += 1) {
        const listed = await octokit.rest.issues.listComments({
          owner,
          repo,
          issue_number: number,
          per_page: 100,
          page,
        });
        comments.push(...listed.data.map(parseComment));
        if (listed.data.length < 100) {
          break;
        }
      }
      return comments;
    },
    async listFiles(number) {
      const files: string[] = [];
      for (let page = 1; page < 20; page += 1) {
        const listed = await octokit.rest.pulls.listFiles({
          owner,
          repo,
          pull_number: number,
          per_page: 100,
          page,
        });
        for (const file of listed.data) {
          if (typeof file.filename === "string") {
            files.push(file.filename);
          }
        }
        if (listed.data.length < 100) {
          break;
        }
      }
      return files;
    },
    async compare(base, head) {
      const compared = await octokit.rest.repos.compareCommitsWithBasehead({
        owner,
        repo,
        basehead: `${base}...${head}`,
        per_page: 100,
      });
      const commits = compared.data.commits ?? [];
      if (typeof compared.data.total_commits === "number" && compared.data.total_commits > commits.length) {
        throw new FactoryError(`compare returned ${commits.length} of ${compared.data.total_commits} commits`);
      }
      return commits.flatMap((entry) => {
        const commit = record(entry, "commit");
        const message = text(record(commit.commit, "commit message").message);
        const sha = text(commit.sha);
        const subject = message.split("\n")[0] ?? "";
        return sha === "" ? [] : [{ sha, subject }];
      });
    },
    async matchingRefs(prefix) {
      const listed = await octokit.rest.git.listMatchingRefs({ owner, repo, ref: prefix });
      return listed.data.flatMap((entry) => {
        const ref = record(entry, "ref");
        const name = text(ref.ref).replace(/^refs\/heads\//, "");
        const sha = text(record(ref.object, "ref object").sha);
        return name === "" || sha === "" ? [] : [{ branch: name, sha }];
      });
    },
    async branchSha(branch) {
      try {
        const found = await octokit.rest.git.getRef({ owner, repo, ref: `heads/${branch}` });
        const sha = found.data.object?.sha;
        return typeof sha === "string" ? sha : null;
      } catch (error) {
        if (statusOf(error) === 404) {
          return null;
        }
        throw error;
      }
    },
    async mainSha() {
      const found = await octokit.rest.git.getRef({ owner, repo, ref: "heads/main" });
      const sha = found.data.object?.sha;
      if (typeof sha !== "string") {
        throw new FactoryError("main has no sha");
      }
      return sha;
    },
    async permission(login) {
      const found = await octokit.rest.repos.getCollaboratorPermissionLevel({ owner, repo, username: login });
      return found.data.permission ?? "";
    },
    async createComment(number, body) {
      await octokit.rest.issues.createComment({ owner, repo, issue_number: number, body });
    },
    async addLabel(number, label) {
      try {
        await octokit.rest.issues.addLabels({ owner, repo, issue_number: number, labels: [label] });
      } catch (error) {
        if (statusOf(error) !== 422) {
          throw error;
        }
      }
    },
    async removeLabel(number, label) {
      try {
        await octokit.rest.issues.removeLabel({ owner, repo, issue_number: number, name: label });
      } catch (error) {
        if (statusOf(error) !== 404) {
          throw error;
        }
      }
    },
    async createRef(branch, sha) {
      try {
        await octokit.rest.git.createRef({ owner, repo, ref: `refs/heads/${branch}`, sha });
        return "created";
      } catch (error) {
        if (statusOf(error) === 422) {
          return "exists";
        }
        throw error;
      }
    },
    async updateRef(branch, sha) {
      await octokit.rest.git.updateRef({ owner, repo, ref: `heads/${branch}`, sha });
    },
    async commitEmpty(parentSha, message) {
      const parent = await octokit.rest.git.getCommit({ owner, repo, commit_sha: parentSha });
      const tree = parent.data.tree?.sha;
      if (typeof tree !== "string") {
        throw new FactoryError("the parent commit has no tree");
      }
      const created = await octokit.rest.git.createCommit({
        owner,
        repo,
        message,
        tree,
        parents: [parentSha],
      });
      if (typeof created.data.sha !== "string") {
        throw new FactoryError("the empty commit has no sha");
      }
      return created.data.sha;
    },
    async createPull(input) {
      const created = await octokit.rest.pulls.create({
        owner,
        repo,
        title: input.title,
        head: input.head,
        base: "main",
        body: input.body,
        draft: input.draft,
      });
      if (typeof created.data.number !== "number" || typeof created.data.html_url !== "string") {
        throw new FactoryError("the pull request was not created");
      }
      return { number: created.data.number, url: created.data.html_url };
    },
    async updateBody(number, body) {
      await octokit.rest.pulls.update({ owner, repo, pull_number: number, body });
    },
    async markReady(number) {
      const pull = await octokit.rest.pulls.get({ owner, repo, pull_number: number });
      const nodeId = text(record(pull.data, "pull").node_id);
      await octokit.graphql(
        "mutation($id: ID!) { markPullRequestReadyForReview(input: { pullRequestId: $id }) { pullRequest { number } } }",
        { id: nodeId },
      );
    },
  };
}
