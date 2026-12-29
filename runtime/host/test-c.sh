#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo build --no-default-features --locked --offline --manifest-path runtime/host/Cargo.toml
cargo run --locked --offline --manifest-path pipeline/Cargo.toml -- release pack "$tmp/program.json" runtime/host/tests/service.fx
cargo run --locked --offline --manifest-path pipeline/Cargo.toml -- release pack "$tmp/self.json" examples/evolving/self_edit.fx
cargo run --locked --offline --manifest-path pipeline/Cargo.toml -- release pack "$tmp/receiver.json" examples/evolving/receiver.fx
cargo run --locked --offline --manifest-path pipeline/Cargo.toml -- release change "$tmp/program.json" "$tmp/change.json" runtime/host/tests/change.json
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror -I runtime/include runtime/host/tests/abi.c \
    "${CARGO_TARGET_DIR:-runtime/host/target}/debug/libfaux_host.a" -lpthread -ldl -lm -o "$tmp/abi"
sh runtime/host/tests/trial.sh "$tmp/change.json" > "$tmp/trial"
"$tmp/abi" "$tmp/program.json" "$tmp/self.json" "$tmp/receiver.json" "$tmp/trial"
