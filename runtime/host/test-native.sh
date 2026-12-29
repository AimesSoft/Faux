#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo build --locked --offline --manifest-path runtime/host/Cargo.toml --features native --lib --example link
cargo run --locked --offline --manifest-path pipeline/Cargo.toml -- release pack "$tmp/program.json" runtime/host/tests/service.fx
cargo run --locked --offline --manifest-path pipeline/Cargo.toml -- release change "$tmp/program.json" "$tmp/change.json" runtime/host/tests/change.json
printf '{"adopt":' > "$tmp/command"
cat "$tmp/change.json" >> "$tmp/command"
printf '}' >> "$tmp/command"
for converter in fail scale; do
    {
        printf '{"migrate":{"generation":0,"change":'
        cat "$tmp/change.json"
        printf ',"migration":[{"convert":["service::total","service::total","adjust::%s"]}]}}' "$converter"
    } > "$tmp/$converter"
done
target=${CARGO_TARGET_DIR:-runtime/host/target}/debug
"$target/examples/link" "$tmp/program.json" "$tmp"
"${CC:-clang}" -O3 -Wno-override-module -c "$tmp/program.ll" -o "$tmp/program.o"
"${CC:-clang}" -O3 -c "$tmp/hosted.c" -o "$tmp/hosted.o"
"${CC:-clang}" -std=c11 -Wall -Wextra -Werror -DFAUX_NATIVE -I runtime/include \
    runtime/host/tests/abi.c "$tmp/symbols.c" "$tmp/program.o" "$tmp/hosted.o" \
    "$target/libfaux_host.a" -lpthread -ldl -lm -o "$tmp/abi"
"$tmp/abi" "$tmp/program.json" "$tmp/catalog.json" "$tmp/application" "$tmp/command" "$tmp/fail" "$tmp/scale"
