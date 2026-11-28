#!/usr/bin/env bash
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$DIR/../.." && pwd)"
OUT="$DIR/out"
mkdir -p "$OUT"

echo "==> [1/4] 运行 shell/wgpu 单元测试"
(cd "$DIR" && cargo test)

echo "==> [2/4] 编译 faux-wgpu (release)"
(cd "$DIR" && cargo build --release)
BIN="$DIR/target/release/faux-wgpu"

COMMON_SRCS=(
  "$ROOT/std/core.fx"
  "$ROOT/std/shell.fx"
  "$ROOT/std/input.fx"
  "$ROOT/std/gfx.fx"
  "$DIR/examples/voxel/world.fx"
  "$DIR/examples/voxel/view.fx"
)

echo "==> [3/4] 真实 GPU 无头渲染：本体场景 -> out/base.png"
"$BIN" "${COMMON_SRCS[@]}" \
  --call voxel.world.setup \
  --width 960 --height 600 --frames 12 \
  --headless-png "$OUT/base.png"

echo "==> [4/4] 真实 GPU 无头渲染：挂入日落 WGSL 后处理模组 -> out/modded.png"
"$BIN" "${COMMON_SRCS[@]}" \
  --mod "$DIR/examples/voxel/mods/sunset_retro.fx" \
  --call voxel.world.setup \
  --width 960 --height 600 --frames 12 \
  --headless-png "$OUT/modded.png"

python3 - "$OUT/base.png" "$OUT/modded.png" <<'PY'
import sys, struct

def check_png(path):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", f"{path} 不是合法 PNG"
    w, h = struct.unpack(">II", data[16:24])
    assert (w, h) == (960, 600), f"{path} 尺寸异常: {w}x{h}"
    assert len(data) > 4000, f"{path} 体积过小（可能是纯色空画面）: {len(data)} bytes"
    return data

a = check_png(sys.argv[1])
b = check_png(sys.argv[2])
assert a != b, "挂入模组前后渲染结果完全一致，模组未生效"
print(f"验证通过: base.png={len(a)} bytes, modded.png={len(b)} bytes (两者存在显著渲染差异)")
PY
