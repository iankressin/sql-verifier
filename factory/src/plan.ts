import { IncompleteParts } from "./errors.js";
import { joinParts, parseMarked, type Marked } from "./markers.js";

export interface PlanSource {
  author: string;
  authorCanWrite: boolean;
  body: string;
  createdAt: string;
  comments: { author: string; body: string; createdAt: string }[];
}

interface Versioned extends Marked {
  createdAt: string;
}

function bodyPlan(source: PlanSource): Versioned {
  const parsed = parseMarked(source.body);
  if (parsed !== null && parsed.kind === "plan" && parsed.attrs.v === "1") {
    return { ...parsed, createdAt: source.createdAt };
  }
  return {
    kind: "plan",
    attrs: { v: "1", part: "1/1" },
    text: source.body,
    createdAt: source.createdAt,
  };
}

export function trustedPlans(source: PlanSource, botLogin: string): Map<number, string> {
  const items: Versioned[] = [];
  if (source.authorCanWrite) {
    items.push(bodyPlan(source));
  }
  for (const comment of source.comments) {
    const parsed = parseMarked(comment.body);
    if (parsed === null || parsed.kind !== "plan") {
      continue;
    }
    const version = Number(parsed.attrs.v ?? "0");
    const trustedFirst = version === 1 && comment.author === source.author && source.authorCanWrite;
    const trustedLater = version >= 2 && comment.author === botLogin;
    if (trustedFirst || trustedLater) {
      items.push({ ...parsed, createdAt: comment.createdAt });
    }
  }
  const grouped = new Map<number, Versioned[]>();
  for (const item of items) {
    const version = Number(item.attrs.v ?? "0");
    const group = grouped.get(version) ?? [];
    group.push(item);
    grouped.set(version, group);
  }
  const plans = new Map<number, string>();
  for (const [version, group] of grouped) {
    try {
      plans.set(version, joinParts(group));
    } catch (error) {
      if (!(error instanceof IncompleteParts)) {
        throw error;
      }
    }
  }
  return plans;
}

export function latestPlan(
  source: PlanSource,
  botLogin: string,
): { version: number; text: string } | null {
  let best: { version: number; text: string } | null = null;
  for (const [version, text] of trustedPlans(source, botLogin)) {
    if (best === null || version > best.version) {
      best = { version, text };
    }
  }
  return best;
}
