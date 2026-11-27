#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/faux-apple-shell-target}"
./prepare.sh
build() {
  xcodebuild -project TideGarden.xcodeproj -scheme "$1" -sdk "$2" -destination "$3" \
    -configuration Release -derivedDataPath "$PWD/out/build" CODE_SIGNING_ALLOWED=NO build >"out/$2.log" 2>&1 || {
    tail -40 "out/$2.log"; return 1;
  }
  tail -2 "out/$2.log"
}
build TideMac macosx 'platform=macOS,arch=arm64'
build TidePhone iphonesimulator 'generic/platform=iOS Simulator'
build TidePhone iphoneos 'generic/platform=iOS'
app=out/build/Build/Products/Release/TideMac.app
codesign --force --sign - --options runtime --timestamp=none "$app"
codesign --verify --strict "$app"
codesign -dv --verbose=4 "$app" 2>&1 | grep 'flags=.*runtime'
"$app/Contents/MacOS/TideMac" --verify | tee out/verify.log
cargo run --locked --release --manifest-path native/Cargo.toml --example frames \
  --target aarch64-apple-darwin | tee out/frames.log
