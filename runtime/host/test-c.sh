#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
. runtime/host/tests/release.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo build --no-default-features --locked --offline --manifest-path runtime/host/Cargo.toml
faux_release pack "$tmp/program.json" runtime/host/tests/service.fx runtime/host/tests/storage.fx
faux_release pack "$tmp/self.json" examples/evolving/self_edit.fx
faux_release pack "$tmp/receiver.json" examples/evolving/receiver.fx
faux_release change "$tmp/program.json" "$tmp/change.json" runtime/host/tests/change.json
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror -I runtime/include runtime/host/tests/abi.c \
    "${CARGO_TARGET_DIR:-runtime/host/target}/debug/libfaux_host.a" -lpthread -ldl -lm -o "$tmp/abi"
faux_prepare "$tmp/change.json" > "$tmp/prepare"
sh runtime/host/tests/trial.sh "$tmp/change.json" > "$tmp/trial"
"$tmp/abi" "$tmp/program.json" "$tmp/self.json" "$tmp/receiver.json" "$tmp/prepare" "$tmp/trial"
