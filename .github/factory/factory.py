#!/usr/bin/env python3
"""Comment and label plumbing for the factory. See README.md in this directory."""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

BOT = "github-actions[bot]"
WRITE_ASSOCIATIONS = {"OWNER", "MEMBER", "COLLABORATOR"}
PLAN_LABEL = "factory:plan"
NEEDS_HUMAN_LABEL = "factory:needs-human"
MAX_PART_BYTES = 60_000
MAX_REWORK_ROUNDS = 3
BRANCH_PATTERN = re.compile(r"^factory/issue-(\d+)$")
MARKER_PATTERN = re.compile(r"\A<!-- factory:([a-z]+)((?: [a-z]+=\S+)*) -->\n?")
END_MARKER = "<!-- factory:end -->"
END_PATTERN = re.compile(r"<!-- factory:end -->\s*\Z")
FENCE_PATTERN = re.compile(r"^\s*(```|~~~)")
BLOCK_HEADING_PATTERN = re.compile(r"^#{1,3} ")


class FactoryError(Exception):
    pass


@dataclass(frozen=True)
class Marked:
    kind: str
    attrs: dict[str, str]
    text: str
    author: str
    association: str
    created_at: str


def gh(*args: str, stdin: str | None = None) -> str:
    result = subprocess.run(
        ["gh", *args], input=stdin, capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        raise FactoryError(f"gh {' '.join(args)} failed: {result.stderr.strip()}")
    return result.stdout


def gh_json_lines(path: str) -> list[dict]:
    out = gh("api", "--paginate", path, "--jq", ".[] | @json")
    return [json.loads(line) for line in out.splitlines() if line.strip()]


def post_comment(number: int, body: str) -> None:
    gh(
        "api", "-X", "POST", f"repos/{{owner}}/{{repo}}/issues/{number}/comments",
        "--input", "-", stdin=json.dumps({"body": body}),
    )


def add_label(number: int, label: str) -> None:
    gh(
        "api", "-X", "POST", f"repos/{{owner}}/{{repo}}/issues/{number}/labels",
        "--input", "-", stdin=json.dumps({"labels": [label]}),
    )


def normalize(text: str) -> str:
    return text.replace("\r\n", "\n")


def marker(kind: str, attrs: dict[str, str]) -> str:
    rendered = "".join(f" {key}={value}" for key, value in attrs.items())
    return f"<!-- factory:{kind}{rendered} -->\n"


def parse_marked(body: str, author: str, association: str, created_at: str) -> Marked | None:
    text = normalize(body or "")
    match = MARKER_PATTERN.match(text)
    if match is None:
        return None
    attrs = dict(pair.split("=", 1) for pair in match.group(2).split())
    content = END_PATTERN.sub("", text[match.end():])
    return Marked(match.group(1), attrs, content, author, association, created_at)


def issue_comments(number: int) -> list[Marked]:
    marked = []
    for comment in gh_json_lines(f"repos/{{owner}}/{{repo}}/issues/{number}/comments"):
        parsed = parse_marked(
            comment.get("body") or "",
            comment["user"]["login"],
            comment.get("author_association", ""),
            comment["created_at"],
        )
        if parsed is not None:
            marked.append(parsed)
    return marked


def size(text: str) -> int:
    return len(text.encode("utf-8"))


def blocks(text: str) -> list[str]:
    result: list[str] = []
    current = ""
    in_fence = False
    for line in text.splitlines(keepends=True):
        if FENCE_PATTERN.match(line):
            in_fence = not in_fence
        starts_block = not in_fence and BLOCK_HEADING_PATTERN.match(line) is not None
        if starts_block and current:
            result.append(current)
            current = ""
        current += line
    if current:
        result.append(current)
    return result


def pieces(block: str, limit: int) -> list[str]:
    if size(block) <= limit:
        return [block]
    result = []
    for line in block.splitlines(keepends=True):
        while size(line) > limit:
            cut = limit
            while size(line[:cut]) > limit:
                cut -= 1
            result.append(line[:cut])
            line = line[cut:]
        result.append(line)
    return result


def split_text(text: str, limit: int = MAX_PART_BYTES) -> list[str]:
    parts: list[str] = []
    current = ""
    for block in blocks(text):
        for piece in pieces(block, limit):
            if current and size(current) + size(piece) > limit:
                parts.append(current)
                current = ""
            current += piece
    if current or not parts:
        parts.append(current)
    return parts


def marked_parts(kind: str, attrs: dict[str, str], text: str) -> list[str]:
    parts = split_text(text)
    total = len(parts)
    return [
        marker(kind, {**attrs, "part": f"{index}/{total}"}) + part + END_MARKER
        for index, part in enumerate(parts, start=1)
    ]


def post_parts(number: int, kind: str, attrs: dict[str, str], text: str) -> None:
    for body in marked_parts(kind, attrs, text):
        post_comment(number, body)


def part_position(item: Marked) -> tuple[int, int]:
    index, total = item.attrs.get("part", "1/1").split("/", 1)
    return int(index), int(total)


def join_group(items: list[Marked]) -> str:
    latest: dict[int, Marked] = {}
    totals = set()
    for item in sorted(items, key=lambda each: each.created_at):
        index, total = part_position(item)
        latest[index] = item
        totals.add(total)
    if len(totals) != 1:
        raise FactoryError(f"parts disagree on their count: {sorted(totals)}")
    total = totals.pop()
    missing = [index for index in range(1, total + 1) if index not in latest]
    if missing:
        raise FactoryError(f"missing parts {missing} of {total}")
    return "".join(latest[index].text for index in range(1, total + 1))


def groups(items: list[Marked], key: str) -> dict[str, list[Marked]]:
    result: dict[str, list[Marked]] = {}
    for item in sorted(items, key=lambda each: each.created_at):
        result.setdefault(item.attrs.get(key, ""), []).append(item)
    return result


def plan_items(number: int) -> list[Marked]:
    issue = json.loads(gh("api", f"repos/{{owner}}/{{repo}}/issues/{number}"))
    author = issue["user"]["login"]
    association = issue.get("author_association", "")
    body = normalize(issue.get("body") or "")
    items = []
    if association in WRITE_ASSOCIATIONS:
        parsed = parse_marked(body, author, association, issue["created_at"])
        if parsed is None or parsed.kind != "plan" or parsed.attrs.get("v") != "1":
            parsed = Marked("plan", {"v": "1", "part": "1/1"}, body, author, association, issue["created_at"])
        items.append(parsed)
    for item in issue_comments(number):
        if item.kind != "plan":
            continue
        version = int(item.attrs.get("v", "0"))
        trusted_first = version == 1 and item.author == author and association in WRITE_ASSOCIATIONS
        trusted_later = version >= 2 and item.author == BOT
        if trusted_first or trusted_later:
            items.append(item)
    return [item for item in items if item.kind == "plan"]


def latest_version(items: list[Marked]) -> int:
    versions = [int(item.attrs.get("v", "0")) for item in items]
    return max(versions, default=0)


def read_plan(number: int) -> tuple[int, str]:
    items = plan_items(number)
    version = latest_version(items)
    if version == 0:
        raise FactoryError(f"issue #{number} has no plan from a trusted author")
    chosen = [item for item in items if item.attrs.get("v") == str(version)]
    return version, join_group(chosen)


def bot_items(number: int, kind: str) -> list[Marked]:
    return [item for item in issue_comments(number) if item.kind == kind and item.author == BOT]


def repository_owner() -> str:
    owner = os.environ.get("GITHUB_REPOSITORY_OWNER")
    if owner:
        return owner
    return gh("repo", "view", "--json", "owner", "--jq", ".owner.login").strip()


def run_link() -> str:
    run_id = os.environ.get("GITHUB_RUN_ID")
    if not run_id:
        return ""
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    return f"{server}/{os.environ.get('GITHUB_REPOSITORY', '')}/actions/runs/{run_id}"


def handoff(number: int, message: str, details: str = "") -> None:
    body = marker("handoff", {}) + f"@{repository_owner()} {message}\n"
    if details.strip():
        body += "\n" + details.rstrip() + "\n"
    link = run_link()
    if link:
        body += f"\nRun: {link}\n"
    post_comment(number, body)
    add_label(number, NEEDS_HUMAN_LABEL)


def write_outputs(**values: object) -> None:
    for key, value in values.items():
        print(f"{key}={value}")


def cmd_file_plan(args: argparse.Namespace) -> None:
    path = Path(args.path)
    title = f"Plan: {path.stem}"
    existing = json.loads(
        gh("issue", "list", "--state", "open", "--search", f'in:title "{title}"', "--json", "number,title")
    )
    clash = [issue["number"] for issue in existing if issue["title"] == title]
    if clash:
        raise FactoryError(f"issue #{clash[0]} already has the title {title!r}")
    bodies = marked_parts("plan", {"v": "1"}, normalize(path.read_text(encoding="utf-8")))
    first, rest = bodies[0], bodies[1:]
    issue = json.loads(
        gh(
            "api", "-X", "POST", "repos/{owner}/{repo}/issues", "--input", "-",
            stdin=json.dumps({"title": title, "body": first}),
        )
    )
    for body in rest:
        post_comment(issue["number"], body)
    add_label(issue["number"], PLAN_LABEL)
    print(issue["html_url"])


def cmd_read_plan(args: argparse.Namespace) -> None:
    version, text = read_plan(args.issue)
    Path(args.out).write_text(text, encoding="utf-8")
    write_outputs(version=version)


def cmd_post_plan(args: argparse.Namespace) -> None:
    version = latest_version(plan_items(args.issue)) + 1
    considerations = normalize(Path(args.considerations).read_text(encoding="utf-8"))
    plan = normalize(Path(args.plan).read_text(encoding="utf-8"))
    if not plan.strip():
        raise FactoryError("the revised plan is empty")
    post_parts(args.issue, "considerations", {"v": str(version)}, considerations)
    post_parts(args.issue, "plan", {"v": str(version)}, plan)
    write_outputs(version=version)


def issue_for_branch(branch: str) -> int:
    match = BRANCH_PATTERN.match(branch)
    if match is None:
        raise FactoryError(f"{branch!r} is not a factory branch")
    return int(match.group(1))


def rework_rounds(number: int) -> int:
    return len(groups(bot_items(number, "rework"), "round"))


def cmd_pr_gate(args: argparse.Namespace) -> None:
    pull = json.loads(gh("api", f"repos/{{owner}}/{{repo}}/pulls/{args.pr}"))
    issue = issue_for_branch(pull["head"]["ref"])
    labels = {label["name"] for label in pull.get("labels", [])}
    rounds = rework_rounds(args.pr)
    reviewed = any(item.attrs.get("sha") == args.sha for item in bot_items(args.pr, "review"))
    files = gh("api", "--paginate", f"repos/{{owner}}/{{repo}}/pulls/{args.pr}/files", "--jq", ".[].filename")
    touches_github = any(name.startswith(".github/") for name in files.splitlines())
    proceed = False
    if pull["state"] != "open":
        reason = "the pull request is not open"
    elif NEEDS_HUMAN_LABEL in labels:
        reason = f"the pull request has {NEEDS_HUMAN_LABEL}"
    elif rounds >= MAX_REWORK_ROUNDS:
        reason = f"{rounds} rework rounds are done"
    elif reviewed:
        reason = f"commit {args.sha} has a review already"
    elif touches_github:
        reason = "the pull request changes files under .github/"
        handoff(
            args.pr,
            "this pull request changes files under `.github/`, which the factory may not change. "
            "The factory stops here; it needs your review.",
        )
    else:
        proceed = True
        reason = "ready for review"
    print(f"gate: {reason}", file=sys.stderr)
    write_outputs(proceed=str(proceed).lower(), rounds=rounds, next_round=rounds + 1, issue=issue)


def cmd_history(args: argparse.Namespace) -> None:
    sections = []
    for item in sorted(
        (each for each in issue_comments(args.pr) if each.author == BOT and each.kind in {"review", "rework"}),
        key=lambda each: each.created_at,
    ):
        if item.kind == "review":
            heading = f"## Review of {item.attrs.get('sha', '?')} (verdict: {item.attrs.get('verdict', '?')})"
        else:
            heading = f"## Rework round {item.attrs.get('round', '?')}"
        sections.append(f"{heading} [part {item.attrs.get('part', '1/1')}]\n\n{item.text.strip()}\n")
    text = "\n".join(sections) if sections else "No earlier reviews or rework on this pull request.\n"
    Path(args.out).write_text(text, encoding="utf-8")


def cmd_latest_review(args: argparse.Namespace) -> None:
    by_sha = groups(bot_items(args.pr, "review"), "sha")
    if not by_sha:
        raise FactoryError(f"pull request #{args.pr} has no review")
    latest_sha = list(by_sha)[-1]
    Path(args.out).write_text(join_group(by_sha[latest_sha]), encoding="utf-8")
    write_outputs(sha=latest_sha)


def cmd_post_review(args: argparse.Namespace) -> None:
    text = normalize(Path(args.file).read_text(encoding="utf-8"))
    post_parts(args.pr, "review", {"sha": args.sha, "verdict": args.verdict}, text)


def cmd_post_rework(args: argparse.Namespace) -> None:
    text = normalize(Path(args.file).read_text(encoding="utf-8"))
    post_parts(args.pr, "rework", {"round": str(args.round), "sha": args.sha}, text)


def cmd_check_mergeable(args: argparse.Namespace) -> None:
    state = "UNKNOWN"
    for _ in range(12):
        state = gh("pr", "view", str(args.pr), "--json", "mergeable", "--jq", ".mergeable").strip()
        if state != "UNKNOWN":
            break
        time.sleep(5)
    write_outputs(mergeable=state)
    if state == "CONFLICTING":
        handoff(
            args.pr,
            "this pull request conflicts with `main`. GitHub starts no workflow on a pull request "
            "with a merge conflict, so the factory stops here.",
        )
        raise FactoryError(f"pull request #{args.pr} conflicts with main")


def cmd_handoff(args: argparse.Namespace) -> None:
    details = ""
    if args.file and Path(args.file).is_file():
        details = normalize(Path(args.file).read_text(encoding="utf-8"))
    handoff(args.number, args.message, details)


def parser() -> argparse.ArgumentParser:
    root = argparse.ArgumentParser(description=__doc__)
    commands = root.add_subparsers(dest="command", required=True)

    file_plan = commands.add_parser("file-plan", help="file a plan as an issue and start the factory")
    file_plan.add_argument("path")
    file_plan.set_defaults(run=cmd_file_plan)

    read = commands.add_parser("read-plan", help="write the latest trusted plan version to a file")
    read.add_argument("--issue", type=int, required=True)
    read.add_argument("--out", required=True)
    read.set_defaults(run=cmd_read_plan)

    post_plan = commands.add_parser("post-plan", help="post considerations and the next plan version")
    post_plan.add_argument("--issue", type=int, required=True)
    post_plan.add_argument("--considerations", required=True)
    post_plan.add_argument("--plan", required=True)
    post_plan.set_defaults(run=cmd_post_plan)

    gate = commands.add_parser("pr-gate", help="decide whether a factory pull request gets a review")
    gate.add_argument("--pr", type=int, required=True)
    gate.add_argument("--sha", required=True)
    gate.set_defaults(run=cmd_pr_gate)

    history = commands.add_parser("history", help="write earlier reviews and rework replies to a file")
    history.add_argument("--pr", type=int, required=True)
    history.add_argument("--out", required=True)
    history.set_defaults(run=cmd_history)

    latest = commands.add_parser("latest-review", help="write the latest review to a file")
    latest.add_argument("--pr", type=int, required=True)
    latest.add_argument("--out", required=True)
    latest.set_defaults(run=cmd_latest_review)

    post_review = commands.add_parser("post-review", help="post a review")
    post_review.add_argument("--pr", type=int, required=True)
    post_review.add_argument("--sha", required=True)
    post_review.add_argument("--verdict", choices=["fix", "pass"], required=True)
    post_review.add_argument("--file", required=True)
    post_review.set_defaults(run=cmd_post_review)

    post_rework = commands.add_parser("post-rework", help="post a rework summary")
    post_rework.add_argument("--pr", type=int, required=True)
    post_rework.add_argument("--round", type=int, required=True)
    post_rework.add_argument("--sha", required=True)
    post_rework.add_argument("--file", required=True)
    post_rework.set_defaults(run=cmd_post_rework)

    mergeable = commands.add_parser("check-mergeable", help="hand off if a pull request conflicts with main")
    mergeable.add_argument("--pr", type=int, required=True)
    mergeable.set_defaults(run=cmd_check_mergeable)

    hand = commands.add_parser("handoff", help="tag the owner and add factory:needs-human")
    hand.add_argument("--number", type=int, required=True)
    hand.add_argument("--message", required=True)
    hand.add_argument("--file")
    hand.set_defaults(run=cmd_handoff)

    return root


def main() -> int:
    args = parser().parse_args()
    try:
        args.run(args)
    except FactoryError as error:
        print(f"factory: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
