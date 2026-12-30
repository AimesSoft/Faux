#!/bin/sh
set -eu
root=$1
case_dir=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d /tmp/faux-init-map.XXXXXX)
export CARGO_TARGET_DIR=/tmp/faux-differential-target
cargo build --offline --manifest-path "$root/compiler/Cargo.toml" --bin fauxc
cargo build --locked --offline --release --manifest-path "$root/pipeline/Cargo.toml"
(cd "$root/formal" && lake build fauxcore)
cd "$case_dir"
"$CARGO_TARGET_DIR/debug/fauxc" run host.fox --mod mod.fox --frames 3 --dump
"$CARGO_TARGET_DIR/debug/fauxc" emit host.fox --mod mod.fox -o "$work"
"$CARGO_TARGET_DIR/release/faux-pipeline" "$work" script.json t --mods m
"$root/formal/.lake/build/bin/fauxcore" script.json "$work/t.json" "$work/m.json"
