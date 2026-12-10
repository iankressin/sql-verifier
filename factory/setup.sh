#!/bin/sh
set -eu

repo=/opt/sqlws
branch="${FACTORY_BRANCH:-main}"
container_uid=1000

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y ca-certificates curl git

if ! docker compose version >/dev/null 2>&1; then
  installer="$(mktemp)"
  curl -fsSL https://get.docker.com -o "$installer"
  sh "$installer"
  rm "$installer"
fi

if [ ! -d "$repo" ]; then
  git clone --branch "$branch" https://github.com/iankressin/sqlws "$repo"
fi

install -d -m 700 -o "$container_uid" -g "$container_uid" /etc/factory/login
