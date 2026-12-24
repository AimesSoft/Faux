#!/bin/bash
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$(cd ../.. && pwd)/target"
export PATH="$PATH:/opt/homebrew/opt/llvm/bin"
nice -n 10 cargo run --manifest-path native/Cargo.toml -p faux-apple-pack --locked --release -j 5
for target in aarch64-apple-{darwin,ios,ios-sim}; do
  nice -n 10 cargo build --manifest-path native/Cargo.toml --locked --release -j 5 --target "$target"
  mkdir -p "out/lib/$target"
  cp "$CARGO_TARGET_DIR/$target/release/libfaux_apple.a" "out/lib/$target/"
done
if [[ ! -d ../../demo/view/node_modules/esbuild && ! -d out/deps/node_modules/esbuild ]]; then
  mkdir -p out/deps; cp ../../demo/view/package{,-lock}.json out/deps/
  nice -n 10 npm ci --prefix out/deps
fi
nice -n 10 node build-view.cjs view/sim.js
nice -n 10 xcodegen generate
