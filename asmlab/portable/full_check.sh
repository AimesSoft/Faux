#!/bin/sh
set -eu
lab=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
root=$(mktemp -d /tmp/c34-check.XXXXXX)
llvm=${LLVM_BIN:-/opt/homebrew/opt/llvm/bin}
revision=${C34_REVISION:-275611b6898f69cd20bfcf341e177d3eea3c33b6}
git archive "$revision" exec runtime | tar -xf - -C "$root"
region=
region_flags='--check-cfg=cfg(c34_region)'
if [ -n "${C34_REGION_RUNTIME:-}" ]; then
    cp -R "$C34_REGION_RUNTIME/src/." "$root/runtime/src/"
    cp "$C34_REGION_RUNTIME/include/n3.h" "$root/runtime/include/"
    region=--region-page
    region_flags="$region_flags --cfg=c34_region"
    printf '区域裁判快照 SHA-256：' >&2
    (cd "$root/runtime" && find src include -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256) >&2
fi
mkdir "$root/exec/src/bin"
cp "$lab/full_check.rs" "$root/exec/src/bin/c34_check.rs"
cp "$lab/full_micro.rs" "$root/exec/src/bin/c34_micro.rs"
cp "$lab/full_span.rs" "$root/exec/src/bin/c34_span.rs"
cp "$lab/full_query.rs" "$root/exec/src/bin/c34_query.rs"
cp "$lab/full_events.rs" "$root/exec/src/bin/c34_events.rs"
cp "$lab/full_places.rs" "$root/exec/src/bin/c34_places.rs"
cp "$lab/full_transfer.rs" "$root/exec/src/bin/c34_transfer.rs"
cp "$lab/full_region.rs" "$root/exec/src/bin/c34_region.rs"
printf '\nfaux-runtime = { path = "../runtime" }\n' >> "$root/exec/Cargo.toml"
export C34_RECORD_PAGE="$root/runtime/src/record_page.rs"
case ${C34_BLOCKS:-0} in
    0) set -- "${1:-}";;
    1) set -- "$1" --bench-blocks "$1";;
    2) set -- "$1" --bench-blocks "$1" --fixed-operands;;
    3) set -- "$1" --bench-blocks "$1" --closed-traces;;
    4) set -- "$1" --bench-blocks "$1" --closed-traces --stable-image;;
    5) set -- "$1" --bench-blocks "$1" --closed-traces --stable-image --cached-loops;;
    *) echo '未知的 C34_BLOCKS 模式' >&2; exit 2;;
esac
inputs=$1
shift
python3 "$lab/full.py" "$root/exec/src/ir.rs" "$root/full.c" ${region:+"$region"} "$@"
if [ -n "$inputs" ]; then
    for case in math calls fields array patch0 patch1 patch3; do
        python3 "$lab/full_micro.py" "$inputs/$case.canon" "$root/full.json" "$inputs/$case.c34.json"
    done
fi
target=${CARGO_TARGET_DIR:-/tmp/c34-check-target}
for triple in aarch64-apple-darwin x86_64-apple-darwin; do
    "$llvm/clang" -target "$triple" -isysroot "$(xcrun --show-sdk-path)" -I"$root/runtime/include" -O3 -Werror -fno-fast-math -ffp-contract=off -c "$root/full.c" -o "$root/$triple.o"
    (cd "$root/exec" && RUSTFLAGS="$region_flags -C link-arg=$root/$triple.o" CARGO_TARGET_DIR="$target" cargo build -j4 --offline --release --target "$triple" --bin c34_check)
    case "$triple" in aarch64-*) machine=arm64;; *) machine=x86_64;; esac
    /usr/bin/arch "-$machine" "$target/$triple/release/c34_check" "$root/full.json"
    if [ -n "$inputs" ]; then
        for case in math calls fields array patch0 patch1 patch3; do
            /usr/bin/arch "-$machine" "$target/$triple/release/c34_check" "$inputs/$case.canon" "$inputs/$case.c34.json" 0
        done
    fi
done
