# Lean 4 对照前端（`formal-front/`）

本目录是用 Lean 4 独立编写的第二个 Faux 前端（可执行程序 `fauxfront`），用来与 `compiler/` 中的 Rust 前端做差分对照，验证词法、语法、名字解析、类型检查、效果与诊断规则是否一致。

## 与其他目录的关系

- 与 `compiler/` 读入相同的 `.fox` 源文件；`compare.py` 同时调用两边前端，对比 `conformance/`、`std/`、`demo/`、`docs/src/` 以及 `sampler/` 生成的随机与变异程序。
- 独立于 `formal/` 中的核心语义证明，只覆盖前端检查，不负责运行或生成机器码。

## 构建与运行

在本目录构建 Lean 前端并单独检查源码：

```sh
lake build
./.lake/build/bin/fauxfront check ../std/core.fox <源文件>… [--mod <模组文件>]…
```

运行与 Rust 前端的批量对照（脚本会先自动构建 `fauxfront`、`fauxc` 与 `sampler/`）：

```sh
python3 formal-front/compare.py
```

## 当前状态

在随机生成的程序上，接受与拒绝结果已与 Rust 前端对齐，未出现一边接受一边拒绝的情况；制品产出与运行行为的对照尚未开始。详细进度见 [docs/src/status.md](../docs/src/status.md)。
