#!/usr/bin/env bash
set -euo pipefail

max_description=65536

die() {
  printf 'plan-pr: %s\n' "$1" >&2
  exit 1
}

if [[ $# -lt 1 || $# -gt 2 || $1 == -* ]]; then
  die "usage: $0 <plan.md> [branch-name]"
fi

plan=$1
[[ $plan == *.md ]] || die "$plan is not a .md file"
[[ -f $plan ]] || die "$plan does not exist"
plan=$(cd "$(dirname "$plan")" && pwd)/$(basename "$plan")

title=$(grep -m1 '^# ' "$plan") || die "the plan needs a title line, such as '# Add CTE support'"
title=${title#\# }
title=${title% Implementation Plan}
grep -qE '^#{2,6} Task [0-9]+' "$plan" || die "the plan needs a heading for each task, such as '### Task 1: Parse WITH'"

name=${2:-$(basename "$plan" .md)}
name=$(printf '%s' "${name#plan/}" | LC_ALL=C tr '[:upper:]' '[:lower:]' | LC_ALL=C tr -cs 'a-z0-9' '-')
name=${name#-}
name=${name%-}
[[ -n $name ]] || die "the branch name needs a letter or a digit"
branch=plan/$name

cd "$(dirname "${BASH_SOURCE[0]}")/.."
repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
existing=$(git ls-remote origin "refs/heads/$branch")
[[ -z $existing ]] || die "$branch is already on GitHub. Pass another name: $0 <plan.md> <branch-name>"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

git fetch --quiet origin main
base=$(git rev-parse FETCH_HEAD)
tree=$(git rev-parse "$base^{tree}")
description=$plan

if (($(wc -m <"$plan") > max_description)); then
  path=docs/plans/$name.md
  blob=$(git hash-object -w "$plan")
  GIT_INDEX_FILE=$work/index git read-tree "$base"
  GIT_INDEX_FILE=$work/index git update-index --add --cacheinfo "100644,$blob,$path"
  tree=$(GIT_INDEX_FILE=$work/index git write-tree)
  description=$work/description.md
  printf 'The plan is in [%s](https://github.com/%s/blob/%s/%s).\n' "$path" "$repo" "$branch" "$path" >"$description"
fi

commit=$(git commit-tree "$tree" -p "$base" -m "Plan: $title")
if ! git push --quiet --force-with-lease="refs/heads/$branch:" origin "$commit:refs/heads/$branch" 2>"$work/push.log"; then
  cat "$work/push.log" >&2
  die "could not push $branch"
fi

if ! gh pr create --repo "$repo" --base main --head "$branch" --title "$title" --body-file "$description"; then
  git push --quiet --force-with-lease="refs/heads/$branch:$commit" origin ":refs/heads/$branch" 2>/dev/null ||
    die "could not open the pull request, and $branch is still on GitHub"
  die "could not open the pull request, so $branch was removed"
fi
