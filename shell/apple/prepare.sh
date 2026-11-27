#!/bin/bash
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/faux-apple-shell-target}"
mkdir -p out/FauxSources/{std,game,mods} out/lib
for target in aarch64-apple-{darwin,ios,ios-sim}; do
  cargo build --manifest-path native/Cargo.toml --locked --release --target "$target"
  mkdir -p "out/lib/$target"
  cp "$CARGO_TARGET_DIR/$target/release/libfaux_apple.a" "out/lib/$target/"
done
cp ../../std/{core,shell}.fx out/FauxSources/std/
cp ../../demo/src/game/*.fx out/FauxSources/game/
cp ../../demo/src/mods/*.fx out/FauxSources/mods/
if [[ ! -d ../../demo/view/node_modules/esbuild && ! -d out/deps/node_modules/esbuild ]]; then
  mkdir -p out/deps; cp ../../demo/view/package{,-lock}.json out/deps/
  npm ci --prefix out/deps
fi
node build-view.cjs view/sim.js
xcodegen generate
