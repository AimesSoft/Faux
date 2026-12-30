#!/bin/bash
# 无 Apple SDK 时，以本机静态库执行同一套选版、调度和外壳请求。
set -euo pipefail
cd "$(dirname "$0")"
export FAUX_PACK_OUT="$(mktemp -d)"
trap 'rm -rf "$FAUX_PACK_OUT"' EXIT
cargo run --locked --offline --manifest-path native/pack/Cargo.toml
export FAUX_STATIC_DIR="$FAUX_PACK_OUT/Static"
cargo run --locked --offline --manifest-path ../../pipeline/Cargo.toml -- release change \
    "$FAUX_STATIC_DIR/base.release" "$FAUX_PACK_OUT/late.change" native/pack/headless/late.json
cargo run --locked --offline --manifest-path ../../pipeline/Cargo.toml -- release change \
    "$FAUX_STATIC_DIR/base.release" "$FAUX_PACK_OUT/Mods/broken.change" native/pack/headless/broken.json
export FAUX_STATIC_RUNTIME=1
export FAUX_STRUCTURED_ONLY=1
cargo test --locked --offline --manifest-path native/pack/headless/Cargo.toml --lib
cargo rustc --locked --offline --manifest-path native/pack/headless/Cargo.toml --lib --crate-type staticlib
lib="${CARGO_TARGET_DIR:-native/pack/target}/debug/libfaux_apple_headless.a"
nm -C "$lib" > "$FAUX_PACK_OUT/symbols" 2>"$FAUX_PACK_OUT/nm.log"
if grep -Eq 'faux::(lexer::Lexer|parser::Parser)' "$FAUX_PACK_OUT/symbols" || \
    grep -aq LLVMOrcCreateLLJIT "$lib"; then
    echo "静态运行器仍包含源码解析器或 ORC" >&2
    exit 1
fi
clang -std=c11 -Wall -Wextra -Werror -I include native/pack/headless/abi.c \
    "$lib" -lpthread -ldl -lm -o "$FAUX_PACK_OUT/abi"
"$FAUX_PACK_OUT/abi" "$FAUX_PACK_OUT/Mods" "$FAUX_PACK_OUT/Data" "$FAUX_PACK_OUT/Cache"
