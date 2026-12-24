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

## 当前状态

世界存储、位置见证、整帧回滚及 Rust/C 接口均已实现并通过测试；完整游戏场景下的热路径正在优化。详细进度见 [docs/src/status.md](../docs/src/status.md)。
