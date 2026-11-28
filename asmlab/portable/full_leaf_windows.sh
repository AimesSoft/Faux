#!/bin/sh
set -eu
lab=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
source=$(CDPATH= cd -- "${1:?需要 full_leaf.sh 生成的目录}" && pwd)
llvm=${LLVM_BIN:-/opt/homebrew/opt/llvm/bin}
root=$(mktemp -d /tmp/c34-leaf-windows.XXXXXX)
remote=E:/faux-work/c34-hot-leaf
cp "$lab/full_leaf_timing.py" "$lab/full_baseline.py" "$root/"
cp -R "$source/leaf" "$root/leaf"
"$llvm/clang" -target x86_64-pc-windows-msvc -O3 -Werror -fno-fast-math -ffp-contract=off -c "$source/full.c" -o "$root/full.obj"
cat > "$root/run.ps1" <<'PS'
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$env:CARGO_TARGET_DIR = 'E:/faux-work/c34-hot-leaf-target'
$env:RUSTFLAGS = "-C link-arg=$PSScriptRoot/full.obj"
cargo build --manifest-path vm/Cargo.toml --release --offline --bin c34_leaf
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$binary = "$env:CARGO_TARGET_DIR/release/c34_leaf.exe"
foreach ($sample in Get-ChildItem leaf/*.json) {
    & $binary "leaf/$($sample.BaseName)" full 0
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    & $binary "leaf/$($sample.BaseName)" faults 0
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
python full_leaf_timing.py $binary leaf --lock E:/faux-work/bench.lock
exit $LASTEXITCODE
PS
cp -R "$source/vm" "$source/exec" "$source/runtime" "$root/"
ssh -o BatchMode=yes shakouzu "New-Item -Force -ItemType Directory $remote | Out-Null"
COPYFILE_DISABLE=1 tar -cf - -C "$root" . | ssh -o BatchMode=yes shakouzu "tar -xf - -C $remote"
ssh -o BatchMode=yes -o ServerAliveInterval=5 -o ServerAliveCountMax=4 shakouzu "powershell -NoProfile -ExecutionPolicy Bypass -File $remote/run.ps1"
