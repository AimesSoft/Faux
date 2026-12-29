#!/bin/bash
# 无 Apple SDK 时，以本机静态库执行同一套选版、调度和外壳请求。
set -euo pipefail
cd "$(dirname "$0")"
export FAUX_PACK_OUT="$(mktemp -d)"
trap 'rm -rf "$FAUX_PACK_OUT"' EXIT
cargo run --locked --offline --manifest-path native/pack/Cargo.toml
export FAUX_STATIC_DIR="$FAUX_PACK_OUT/Static"
cargo test --locked --offline --manifest-path native/pack/headless/Cargo.toml --lib
