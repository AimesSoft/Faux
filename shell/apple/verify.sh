#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$(cd ../.. && pwd)/target"
export PATH="$PATH:/opt/homebrew/opt/llvm/bin"
./prepare.sh
export FAUX_STATIC_RUNTIME=1 FAUX_STRUCTURED_ONLY=1
nice -n 10 cargo test --locked --release -j 5 --manifest-path native/Cargo.toml --lib
build() {
  nice -n 10 xcodebuild -jobs 5 -project FauxStream.xcodeproj -scheme "$1" -sdk "$2" -destination "$3" \
    -configuration Release -derivedDataPath "$PWD/out/build" CODE_SIGNING_ALLOWED=NO build >"out/$2.log" 2>&1 || {
    tail -40 "out/$2.log"; return 1;
  }
  tail -2 "out/$2.log"
}
build StreamMac macosx 'platform=macOS,arch=arm64'
build StreamPhone iphonesimulator 'generic/platform=iOS Simulator'
build StreamPhone iphoneos 'generic/platform=iOS'
products="$PWD/out/build/Build/Products"
app="$products/Release/StreamMac.app"
phone="$products/Release-iphoneos/StreamPhone.app"
sim="$products/Release-iphonesimulator/StreamPhone.app/StreamPhone"
file "$phone/StreamPhone" | grep arm64
plutil -extract UIFileSharingEnabled raw "$phone/Info.plist" | grep -qx true
nm "$phone/StreamPhone" > out/iphoneos-linked.log
grep -Eq ' [Tt] _region[0-9]+$' out/iphoneos-linked.log
grep -Eq ' [Tt] _n6_hosted_[0-9]+$' out/iphoneos-linked.log
nm -A -u out/lib/aarch64-apple-ios/libfaux_apple.a > out/iphoneos-symbols.log 2>/dev/null
if grep -E ':faux_native-.* _(dlopen|dlsym|dlclose)$' out/iphoneos-symbols.log; then
  echo "真机 Faux 仍然引用动态装载接口" >&2
  exit 1
fi
if find "$phone" \( -name '*.fox' -o -name '*.ll' -o -name '*.c' -o -name '*.dylib' \) | grep .; then
  echo "真机包中出现非预期的源码或动态库" >&2
  exit 1
fi
if [[ "${FAUX_UNSIGNED:-0}" == 1 ]]; then
  echo "免签验证：不执行 Mac 临时签名与签名检查"
else
  codesign --force --sign - --options runtime --timestamp=none "$app"
  codesign --verify --strict "$app"
  codesign -dv --verbose=4 "$app" 2>&1 | grep 'flags=.*runtime'
fi
device="${FAUX_SIMULATOR:-$(xcrun simctl list devices available -j | node -e '
  const devices = JSON.parse(require("fs").readFileSync(0, "utf8")).devices;
  const ids = Object.entries(devices).filter(([rt]) => rt.includes(".iOS-")).flatMap(([, list]) => list);
  if (!ids.length) throw Error("没有可用的 iOS 模拟器");
  console.log(ids[0].udid);
')}"
work="$PWD/out"
mac_run() {
  FAUX_APP_DATA="$work/mac-data" nice -n 10 "$app/Contents/MacOS/StreamMac" "$@"
}
sim_run() {
  SIMCTL_CHILD_FAUX_APP_DATA="$work/sim-data" nice -n 10 xcrun simctl spawn --standalone "$device" "$sim" "$@"
}
mac_run --verify 2>&1 | tee out/verify.log
grep -q FAUX_VERIFY_OK out/verify.log
sim_run --verify 2>&1 | tee out/verify-sim.log
grep -q FAUX_VERIFY_OK out/verify-sim.log

work=$(mktemp -d "$PWD/out/bench.XXXXXX")
while ! mkdir /tmp/faux-bench.d 2>/dev/null; do sleep 2; done
trap 'rmdir /tmp/faux-bench.d' EXIT
mac_run --benchmark 2>&1 | tee out/frames.log
grep -q FAUX_BENCH_OK out/frames.log
sim_run --benchmark 2>&1 | tee out/frames-sim.log
grep -q FAUX_BENCH_OK out/frames-sim.log
cp "$work/mac-data/benchmark.json" out/frames.json
cp "$work/sim-data/benchmark.json" out/frames-sim.json
