#!/usr/bin/env bash
set -Eeuo pipefail

if [[ "${CLAUDE_CODE_REMOTE:-}" != true ]]; then
  exit 0
fi

trap 'echo "Cloud setup failed at line $LINENO of .claude/cloud-setup.sh. Report this before you build."; exit 0' ERR

z3_version=5.4.1
z3_sys_version=0.14.2
z3_dir=/opt/z3-$z3_version
cargo_config="${CARGO_HOME:-$HOME/.cargo}/config.toml"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

download() {
  local url=$1 sha256=$2 file=$3
  curl --fail --silent --show-error --location --retry 3 --output "$file" "$url"
  echo "$sha256  $file" | sha256sum --check --quiet
}

install_tool() {
  local name=$1 url=$2 sha256=$3
  if command -v "$name" >/dev/null; then
    return
  fi
  mkdir "$work/$name"
  download "$url" "$sha256" "$work/$name.tar.gz"
  tar -xzf "$work/$name.tar.gz" -C "$work/$name"
  install -m 755 "$(find "$work/$name" -type f -name "$name")" "/usr/local/bin/$name"
}

install_z3() {
  if [[ -f "$z3_dir/bin/libz3.a" ]]; then
    return
  fi
  download \
    "https://github.com/Z3Prover/z3/releases/download/z3-$z3_version/z3-$z3_version-x64-glibc-2.39.zip" \
    b548bac48ef2452b4e09ea2945cf4b011d5f43fcf39e4799df268ee7e0769d85 \
    "$work/z3.zip"
  python3 -I -m zipfile -e "$work/z3.zip" "$work/z3"
  rm -rf "$z3_dir"
  mv "$work/z3/z3-$z3_version-x64-glibc-2.39" "$z3_dir"
}

point_cargo_at_z3() {
  mkdir -p "$(dirname "$cargo_config")"
  if grep -qsF '[target.x86_64-unknown-linux-gnu.z3]' "$cargo_config"; then
    return
  fi
  cat >> "$cargo_config" <<TOML

[target.x86_64-unknown-linux-gnu.z3]
rustc-link-search = ["native=$z3_dir/bin"]
rustc-link-lib = ["static=z3", "stdc++"]
version_major = "5"
version_minor = "4"
version_patch = "1"
TOML
}

install_tool just \
  https://github.com/casey/just/releases/download/1.59.0/just-1.59.0-x86_64-unknown-linux-musl.tar.gz \
  409044617b6f06517c1035e55ca38c8c856ff8b650e41bc2aa1ef82d5903a23e
install_tool cargo-nextest \
  https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-x86_64-unknown-linux-gnu.tar.gz \
  d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a
install_tool cargo-deny \
  https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.2/cargo-deny-0.22.2-x86_64-unknown-linux-musl.tar.gz \
  9f831cfb5d03a5093c0810091a7bd3b5e4724a1288cbe5718d8ce8cef2590adf
install_tool cargo-machete \
  https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-x86_64-unknown-linux-musl.tar.gz \
  785d381985140ffa172246d82089adeb7f2eb9c774d961c48f77a4494023afb5
install_z3
point_cargo_at_z3

if ! grep -A1 '^name = "z3-sys"$' "$CLAUDE_PROJECT_DIR/Cargo.lock" | grep -qF "version = \"$z3_sys_version\""; then
  echo "Cargo.lock no longer uses z3-sys $z3_sys_version. Check that Z3 $z3_version in .claude/cloud-setup.sh still matches."
fi
echo "Cloud setup done: just, cargo-nextest, cargo-deny, cargo-machete and Z3 $z3_version are installed."
