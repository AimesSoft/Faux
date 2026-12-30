#!/usr/bin/env bash
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$DIR/../.." && pwd)"
OUT="$DIR/out"
mkdir -p "$OUT"

echo "==> [1/6] 运行 shell/wgpu 单元测试"
nice -n 10 cargo test --manifest-path "$DIR/Cargo.toml" -j 5

echo "==> [2/6] 编译 faux-wgpu (release)"
nice -n 10 cargo build --manifest-path "$DIR/Cargo.toml" -j 5 --release
BIN="${CARGO_TARGET_DIR:-$DIR/target}/release/faux-wgpu"
while ! mkdir /tmp/faux-bench.d 2>/dev/null; do sleep 2; done
trap 'rmdir /tmp/faux-bench.d' EXIT

COMMON_SRCS=(
  "$DIR/api/input.fox"
  "$DIR/api/gfx.fox"
  "$DIR/examples/voxel/world.fox"
  "$DIR/examples/voxel/view.fox"
)

echo "==> [3/6] 真实 GPU 无头渲染：本体场景 -> out/base.png"
"$BIN" "${COMMON_SRCS[@]}" \
  --call voxel.world.setup \
  --width 960 --height 600 --frames 12 \
  --headless-png "$OUT/base.png"

echo "==> [4/6] 真实 GPU 无头渲染：挂入日落 WGSL 后处理模组 -> out/modded.png"
"$BIN" "${COMMON_SRCS[@]}" \
  --mod "$DIR/examples/voxel/mods/sunset_retro.fox" \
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

echo "==> [5/6] 模组读资源根目录之外的贴图会被拒绝"
mkdir -p "$OUT/assets"
ln -sf ../base.png "$OUT/assets/link.png"
cp "$OUT/base.png" "$OUT/assets/ok.png"
cat > "$OUT/escape.fox" <<'FX'
module mod_escape : view
use std.game.*
use wgpu.gfx.*

system escape in render {
    load_texture(0, "/etc/hosts")
    load_texture(1, "../../x.png")
    load_texture(2, "../base.png")
    load_texture(3, "link.png")
    load_texture(4, "ok.png")
}
FX
ERR="$("$BIN" "${COMMON_SRCS[@]}" --mod "$OUT/escape.fox" --call voxel.world.setup \
  --asset-root "$OUT/assets" --frames 1 --headless-png "$OUT/escape.png" 2>&1 >/dev/null)"
for path in /etc/hosts ../../x.png ../base.png link.png; do
  grep -qF "path=$path: 拒绝" <<<"$ERR" || { echo "没有拒绝 $path：$ERR"; exit 1; }
done
if grep -qF "path=ok.png" <<<"$ERR"; then echo "资源根目录里的贴图没有加载：$ERR"; exit 1; fi
echo "$ERR"

echo "==> 后处理编译失败时只隔离该着色器"
ERR="$("$BIN" "${COMMON_SRCS[@]}" --mod "$DIR/tests/broken_filter.fox" --call voxel.world.setup \
  --width 960 --height 600 --frames 12 --headless-png "$OUT/recovered.png" 2>&1 >/dev/null)"
grep -q 'broken.*编译失败' <<<"$ERR"
cmp "$OUT/base.png" "$OUT/recovered.png"

echo "==> [6/6] 程序画风：曲面、骨骼、镜面在三档引擎里画面一致，写错的画风退回内置"
LOOK_SRCS=(
  "$DIR/api/input.fox"
  "$DIR/api/gfx.fox"
  "$DIR/examples/look/world.fox"
  "$DIR/examples/look/shapes.fox"
  "$DIR/examples/look/view.fox"
)
for engine in interp vm native; do
  "$BIN" "${LOOK_SRCS[@]}" --backend "$engine" --width 960 --height 600 --frames 6 \
    --headless-png "$OUT/look-$engine.png"
done
cmp "$OUT/look-interp.png" "$OUT/look-vm.png"
cmp "$OUT/look-interp.png" "$OUT/look-native.png"
ERR="$("$BIN" "${LOOK_SRCS[@]}" --mod "$DIR/tests/broken_look.fox" \
  --width 960 --height 600 --frames 6 --headless-png "$OUT/look-broken.png" 2>&1 >/dev/null)"
[ "$(grep -c 'broken.*编译失败' <<<"$ERR")" = 1 ] || { echo "写错的画风应只报一次：$ERR"; exit 1; }
"$BIN" "${LOOK_SRCS[@]}" --mod "$DIR/tests/builtin_look.fox" \
  --width 960 --height 600 --frames 6 --headless-png "$OUT/look-builtin.png"
cmp "$OUT/look-broken.png" "$OUT/look-builtin.png"
if cmp -s "$OUT/look-builtin.png" "$OUT/look-interp.png"; then echo "程序画风没有生效"; exit 1; fi
