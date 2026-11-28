#!/bin/sh
set -eu
lab=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
captures=${1:?需要真实热点采样目录}
revision=825c109fd4c56cfec15dede3b3f7057c006f6c04
root=$(mktemp -d /tmp/c34-leaf.XXXXXX)
target=${CARGO_TARGET_DIR:-/tmp/c34-leaf-target}
llvm=${LLVM_BIN:-/opt/homebrew/opt/llvm/bin}
git archive "$revision" exec runtime vm | tar -xf - -C "$root"
mkdir -p "$root/vm/src/bin"
cp "$lab/full_leaf.rs" "$root/vm/src/bin/c34_leaf.rs"
python3 "$lab/full.py" "$root/exec/src/ir.rs" "$root/full.c"
python3 "$lab/full_leaf.py" "$captures" "$root/full.json" "$root/leaf"
for triple in aarch64-apple-darwin x86_64-apple-darwin; do
    "$llvm/clang" -target "$triple" -isysroot "$(xcrun --show-sdk-path)" -O3 -Werror -fno-fast-math -ffp-contract=off -c "$root/full.c" -o "$root/$triple.o"
    (cd "$root/vm" && RUSTFLAGS="-C link-arg=$root/$triple.o" CARGO_TARGET_DIR="$target" cargo build -j4 --offline --release --target "$triple" --bin c34_leaf)
    for sample in "$root"/leaf/*.json; do
        "$target/$triple/release/c34_leaf" "${sample%.json}" full 0
        "$target/$triple/release/c34_leaf" "${sample%.json}" faults 0
    done
done
printf '%s\n' "$root"
