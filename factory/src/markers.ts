import { IncompleteParts } from "./errors.js";

const MARKER_PATTERN = /^<!-- factory:([a-z]+)((?: [a-z]+=\S+)*) -->\n?/;
const END_PATTERN = /<!-- factory:end -->\s*$/;
const FENCE_PATTERN = /^\s*(```|~~~)/;
const BLOCK_HEADING_PATTERN = /^#{1,3} /;

export interface Marked {
  kind: string;
  attrs: Record<string, string>;
  text: string;
}

export function normalize(text: string): string {
  return text.replace(/\r\n/g, "\n");
}

export function byteLength(text: string): number {
  return Buffer.byteLength(text);
}

export function parseMarked(body: string): Marked | null {
  const text = normalize(body);
  const match = MARKER_PATTERN.exec(text);
  if (match === null) {
    return null;
  }
  const attrs: Record<string, string> = {};
  const rawAttrs = match[2] ?? "";
  for (const pair of rawAttrs.split(" ")) {
    if (pair === "") {
      continue;
    }
    const eq = pair.indexOf("=");
    if (eq <= 0) {
      continue;
    }
    attrs[pair.slice(0, eq)] = pair.slice(eq + 1);
  }
  const kind = match[1];
  if (kind === undefined) {
    return null;
  }
  return { kind, attrs, text: text.slice(match[0].length).replace(END_PATTERN, "") };
}

export function formatMarker(kind: string, attrs: Record<string, string>): string {
  const rendered = Object.entries(attrs)
    .map(([key, value]) => ` ${key}=${value}`)
    .join("");
  return `<!-- factory:${kind}${rendered} -->\n`;
}

function linesOf(text: string): string[] {
  const lines: string[] = [];
  let start = 0;
  for (let index = 0; index < text.length; index += 1) {
    if (text[index] === "\n") {
      lines.push(text.slice(start, index + 1));
      start = index + 1;
    }
  }
  if (start < text.length || text.length === 0) {
    if (start < text.length) {
      lines.push(text.slice(start));
    }
  }
  return lines;
}

export function blocks(text: string): string[] {
  const result: string[] = [];
  let current = "";
  let inFence = false;
  for (const line of linesOf(text)) {
    if (FENCE_PATTERN.test(line)) {
      inFence = !inFence;
    }
    const startsBlock = !inFence && BLOCK_HEADING_PATTERN.test(line);
    if (startsBlock && current !== "") {
      result.push(current);
      current = "";
    }
    current += line;
  }
  if (current !== "") {
    result.push(current);
  }
  return result;
}

function takeBytes(text: string, limit: number): string {
  let cut = Math.min(text.length, limit);
  while (cut > 0 && byteLength(text.slice(0, cut)) > limit) {
    cut -= 1;
  }
  return text.slice(0, cut);
}

function pieces(block: string, limit: number): string[] {
  if (byteLength(block) <= limit) {
    return [block];
  }
  const result: string[] = [];
  for (const line of linesOf(block)) {
    let rest = line;
    while (byteLength(rest) > limit) {
      const cut = takeBytes(rest, limit);
      if (cut === "") {
        break;
      }
      result.push(cut);
      rest = rest.slice(cut.length);
    }
    if (rest !== "") {
      result.push(rest);
    }
  }
  return result;
}

export function splitText(text: string, limit = 60_000): string[] {
  const parts: string[] = [];
  let current = "";
  for (const block of blocks(text)) {
    for (const piece of pieces(block, limit)) {
      if (current !== "" && byteLength(current) + byteLength(piece) > limit) {
        parts.push(current);
        current = "";
      }
      current += piece;
    }
  }
  if (current !== "" || parts.length === 0) {
    parts.push(current);
  }
  return parts;
}

export function formatParts(
  kind: string,
  attrs: Record<string, string>,
  text: string,
  limit = 60_000,
): string[] {
  const parts = splitText(normalize(text), limit);
  const total = parts.length;
  return parts.map((part, index) => {
    return (
      formatMarker(kind, { ...attrs, part: `${index + 1}/${total}` }) +
      part +
      "<!-- factory:end -->"
    );
  });
}

function partPosition(attrs: Record<string, string>): [number, number] {
  const raw = attrs.part ?? "1/1";
  const [indexText, totalText] = raw.split("/", 2);
  const index = Number(indexText);
  const total = Number(totalText);
  if (!Number.isInteger(index) || !Number.isInteger(total) || index < 1 || total < 1) {
    throw new IncompleteParts(`part ${raw} is not a position`);
  }
  return [index, total];
}

export function joinParts(
  items: { attrs: Record<string, string>; text: string; createdAt?: string }[],
): string {
  const latest = new Map<number, { text: string; createdAt: string; order: number }>();
  const totals = new Set<number>();
  items.forEach((item, order) => {
    const [index, total] = partPosition(item.attrs);
    totals.add(total);
    const createdAt = item.createdAt ?? "";
    const current = latest.get(index);
    const newer =
      current === undefined ||
      createdAt > current.createdAt ||
      (createdAt === current.createdAt && order >= current.order);
    if (newer) {
      latest.set(index, { text: item.text, createdAt, order });
    }
  });
  if (totals.size !== 1) {
    throw new IncompleteParts(`parts disagree on their count: ${[...totals].sort((a, b) => a - b).join(", ")}`);
  }
  const total = [...totals][0];
  if (total === undefined) {
    throw new IncompleteParts("parts disagree on their count");
  }
  const missing: number[] = [];
  for (let index = 1; index <= total; index += 1) {
    if (!latest.has(index)) {
      missing.push(index);
    }
  }
  if (missing.length > 0) {
    throw new IncompleteParts(`missing parts ${missing.join(", ")} of ${total}`);
  }
  let joined = "";
  for (let index = 1; index <= total; index += 1) {
    joined += latest.get(index)?.text ?? "";
  }
  return joined;
}
