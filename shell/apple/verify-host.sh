#!/bin/bash
# 无 Apple SDK 时，以本机静态库执行同一套选版、调度和外壳请求。
set -euo pipefail
cd "$(dirname "$0")"
export FAUX_PACK_OUT="$(mktemp -d)"
trap 'rm -rf "$FAUX_PACK_OUT"' EXIT
cargo run --locked --offline --manifest-path native/pack/Cargo.toml
export FAUX_STATIC_DIR="$FAUX_PACK_OUT/Static"
export FAUX_STATIC_RUNTIME=1
cargo test --locked --offline --manifest-path native/pack/headless/Cargo.toml --lib
cargo rustc --locked --offline --manifest-path native/pack/headless/Cargo.toml --lib --crate-type staticlib
clang -std=c11 -Wall -Wextra -Werror -I include native/pack/headless/abi.c \
    "${CARGO_TARGET_DIR:-native/pack/target}/debug/libfaux_apple_headless.a" \
    -lpthread -ldl -lm -o "$FAUX_PACK_OUT/abi"
"$FAUX_PACK_OUT/abi" "$FAUX_PACK_OUT/Mods" "$FAUX_PACK_OUT/Data" "$FAUX_PACK_OUT/Cache"
