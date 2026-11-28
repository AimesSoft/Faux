#!/bin/sh
set -eu
lab=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
inputs=$(CDPATH= cd -- "$1" && pwd)
case ${2:-} in
    '') bench=;;
    --bench) bench=-Bench;;
    *) echo '只接受可选的 --bench' >&2; exit 2;;
esac
root=$(mktemp -d /tmp/c34-windows.XXXXXX)
revision=${C34_REVISION:-275611b6898f69cd20bfcf341e177d3eea3c33b6}
llvm=${LLVM_BIN:-/opt/homebrew/opt/llvm/bin}
git archive "$revision" exec runtime | tar -xf - -C "$root"
region=
remote=E:/faux-work/c34-full
if [ -n "${C34_REGION_RUNTIME:-}" ]; then
    cp -R "$C34_REGION_RUNTIME/src/." "$root/runtime/src/"
    cp "$C34_REGION_RUNTIME/include/n3.h" "$root/runtime/include/"
    region=--region-page
    remote=E:/faux-work/c34-array-window
fi
mkdir -p "$root/exec/src/bin" "$root/inputs"
cp "$lab/full_check.rs" "$root/exec/src/bin/c34_check.rs"
cp "$lab/full_micro.rs" "$root/exec/src/bin/c34_micro.rs"
cp "$lab/full_span.rs" "$root/exec/src/bin/c34_span.rs"
cp "$lab/full_query.rs" "$root/exec/src/bin/c34_query.rs"
cp "$lab/full_events.rs" "$root/exec/src/bin/c34_events.rs"
cp "$lab/full_places.rs" "$root/exec/src/bin/c34_places.rs"
cp "$lab/full_transfer.rs" "$root/exec/src/bin/c34_transfer.rs"
cp "$lab/full_region.rs" "$root/exec/src/bin/c34_region.rs"
printf '\nfaux-runtime = { path = "../runtime" }\n' >> "$root/exec/Cargo.toml"
cp "$lab/full_baseline.py" "$lab/full_array_timing.py" "$lab/../../bench/results.json" "$root/"
case ${C34_BLOCKS:-0} in
    0) python3 "$lab/full.py" "$root/exec/src/ir.rs" "$root/full.c" ${region:+"$region"};;
    5) python3 "$lab/full.py" "$root/exec/src/ir.rs" "$root/full.c" ${region:+"$region"} --bench-blocks "$inputs" --closed-traces --stable-image --cached-loops;;
    *) echo 'Windows 只接受单段模式或完整闭合路径模式' >&2; exit 2;;
esac
for case in math calls fields array patch0 patch1 patch3; do
    cp "$inputs/$case.canon" "$inputs/$case.exec" "$root/inputs/"
    python3 "$lab/full_micro.py" "$inputs/$case.canon" "$root/full.json" "$root/inputs/$case.c34.json"
done
if [ -n "$region" ]; then
    printf '区域裁判快照 SHA-256：' >&2
    (cd "$root/runtime" && find src include -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256) >&2
    mkdir "$root/headers"
    printf 'void *memcpy(void *, const void *, __SIZE_TYPE__);\n' > "$root/headers/string.h"
    touch "$root/region.enabled"
    set -- -ffreestanding -isystem "$root/headers" -I"$root/runtime/include"
else
    set --
fi
"$llvm/clang" -target x86_64-pc-windows-msvc -O3 -Werror -fno-fast-math -ffp-contract=off "$@" -c "$root/full.c" -o "$root/full.obj"
cat > "$root/run.ps1" <<'PS'
param([switch]$Bench)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$env:CARGO_TARGET_DIR = 'E:/faux-work/c34-full-target'
$env:C34_RECORD_PAGE = "$PSScriptRoot/runtime/src/record_page.rs"
$env:RUSTFLAGS = "--check-cfg=cfg(c34_region) -C link-arg=$PSScriptRoot/full.obj"
if (Test-Path region.enabled) {
    $env:CARGO_TARGET_DIR = 'E:/faux-work/c34-array-window-target'
    $env:RUSTFLAGS += ' --cfg=c34_region'
}
cargo build --manifest-path exec/Cargo.toml --release --offline --bin c34_check
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$binary = "$env:CARGO_TARGET_DIR/release/c34_check.exe"
& $binary full.json
if ($LASTEXITCODE) { exit $LASTEXITCODE }
foreach ($case in 'math','calls','fields','array','patch0','patch1','patch3') {
    & $binary "inputs/$case.canon" "inputs/$case.c34.json" 0
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
if ($Bench) {
    python full_baseline.py E:/faux-work/c34-legacy/target/release/faux-vm.exe inputs results.json --lock E:/faux-work/bench.lock --full $binary
    exit $LASTEXITCODE
}
PS
ssh -o BatchMode=yes shakouzu "New-Item -Force -ItemType Directory $remote | Out-Null"
COPYFILE_DISABLE=1 tar -cf - -C "$root" . | ssh -o BatchMode=yes shakouzu "tar -xf - -C $remote"
ssh -o BatchMode=yes -o ServerAliveInterval=5 -o ServerAliveCountMax=4 shakouzu "powershell -NoProfile -ExecutionPolicy Bypass -File $remote/run.ps1 $bench"
