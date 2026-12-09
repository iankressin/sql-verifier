import { FactoryError } from "./errors.js";

const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,62}$/;

export function planSlug(stem: string): string {
  const slug = stem
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 63);
  if (!NAME.test(slug)) {
    throw new FactoryError(`plan name ${stem} cannot be a branch`);
  }
  return slug;
}

export function planNameFromBranch(branch: string): string | null {
  const match = /^plan\/([A-Za-z0-9][A-Za-z0-9._-]{0,62})$/.exec(branch);
  const name = match?.[1];
  if (name === undefined || !NAME.test(name)) {
    return null;
  }
  return name;
}

export function planBranch(name: string): string {
  return `plan/${name}`;
}

export function taskBranch(name: string, taskId: number): string {
  return `plan-tasks/${name}/task-${taskId}`;
}

export function isGuardedPath(path: string): boolean {
  return (
    path === ".github" ||
    path.startsWith(".github/") ||
    path === "factory" ||
    path.startsWith("factory/") ||
    path === ".cursor" ||
    path.startsWith(".cursor/")
  );
}
