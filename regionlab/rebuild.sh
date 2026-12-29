#!/bin/sh
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/regionlab-target}"
out=$(mktemp -d "${TMPDIR:-/tmp}/regionlab.XXXXXXXX")
echo "区域实验输出 $out"
cargo build --locked --offline --manifest-path ../compiler/Cargo.toml --bin fauxc
cargo build --locked --offline --manifest-path Cargo.toml
python3 -B fixture.py "$CARGO_TARGET_DIR/debug" "$out"
