#!/bin/bash
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$(cd ../.. && pwd)/target"
export PATH="$PATH:/opt/homebrew/opt/llvm/bin"
nice -n 10 cargo run --manifest-path native/pack/Cargo.toml --locked --release -j 5
nice -n 10 cargo run --manifest-path ../../pipeline/Cargo.toml --locked --release -j 5 -- \
  release change out/Static/base.release out/late.change native/pack/headless/late.json
export FAUX_STATIC_RUNTIME=1 FAUX_STRUCTURED_ONLY=1
for target in aarch64-apple-{darwin,ios,ios-sim}; do
  nice -n 10 cargo build --manifest-path native/Cargo.toml --locked --release -j 5 --target "$target"
  mkdir -p "out/lib/$target"
  cp "$CARGO_TARGET_DIR/$target/release/libfaux_apple.a" "out/lib/$target/"
done
mkdir -p out/Web
cp view/index.html view/sim.js view/mobile.css out/Web/
nice -n 10 xcodegen generate
