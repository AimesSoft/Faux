#!/bin/sh
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR=/tmp/regionlab-target
cargo build --locked --offline --release --manifest-path ../compiler/Cargo.toml --bin fauxc
cargo build --locked --offline --release --manifest-path Cargo.toml
cp "$CARGO_TARGET_DIR/release/regionlab" "$CARGO_TARGET_DIR/release/lab"
cp "$CARGO_TARGET_DIR/release/regionlab" "$CARGO_TARGET_DIR/release/clocklab"
for name in math fields array calls; do
    "$CARGO_TARGET_DIR/release/fauxc" emit ../bench/faux/common.fx "../bench/faux/$name.fx" -o "bench-core/$name"
    "$CARGO_TARGET_DIR/release/lab" "bench-core/$name" "products/$name" kernel::tick
done
set -- tidegarden.currents::drift tidegarden.currents::advance_tide tidegarden.production::absorb tidegarden.weather::shelter_at tidegarden.rays::nearest_mote tidegarden.commands::harvest
"$CARGO_TARGET_DIR/release/lab" ../native/generated/program/demo products/demo "$@"
python3 fixture.py
"$CARGO_TARGET_DIR/release/lab" fixture-core products/fixture "$@" lab::prepare lab::shelter lab::nearest
python3 variants.py
python3 census.py
python3 families.py
