# 第二档运行时（`runtime/`）

本目录实现第二档执行引擎共用的运行时（`faux-runtime`），提供世界存储、带存在见证的位置读写与编辑、整帧检查点回滚，同时暴露 Rust 接口与 C 接口（头文件在 `include/n3.h`，编译产物包含 `rlib` 与 `staticlib`）。

## 与其他目录的关系

- 被 `vm/` 与 `native/` 共同链接，承载模块状态、实体、组件、集合与位置见证等运行期状态。
- 与 `exec/` 的安全参考模型核对位置延续、失效与回滚语义。
- `compare.py` 复用 `bench/ref.lua` 等参照脚本测量微内核耗时。

## 构建与运行

在本目录运行单元测试与契约、回放、快速路径测试：

```sh
cargo test
```

与关闭 JIT 的 LuaJIT 对照微内核（依赖本机 `luajit`）：

```sh
python3 compare.py
```

## C 接口

[坐标距离示例](examples/coordinate_distance.c) 从两个对象读取嵌套字段，分别用 v1、v2 验证有效的安装序号、过期引用和故障位置。[C11 测试](tests/native.c) 还检查空输入、失效位置和跨布局快照赋值的错误返回，以及失败后原值和输出参数不变。Linux 下在本目录执行

```sh
(
set -eu
cargo build --locked --offline --lib
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
for source in tests/native.c examples/coordinate_distance.c examples/region_v2.c; do
  clang -std=c11 -Wall -Wextra -Werror -Iinclude "$source" \
    "${CARGO_TARGET_DIR:-target}/debug/libfaux_runtime.a" -lpthread -ldl -lm -o "$out/check"
  "$out/check"
done
)
```

完整程序的装载、调用和变更使用[宿主函数表](host/README.md)。
