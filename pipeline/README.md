# 装载管线（`pipeline/`）

本目录实现 Faux 的装载管线（`faux-pipeline`），负责将核心形分发制品依次完成链接、数据阶段冻结、效果检查、补丁织入，并降级为执行形。

## 与其他目录的关系

- 上游消费 `compiler/`（`fauxc emit`）产出的核心形 JSON 制品。
- 下游产出 `exec/` 定义的执行形，并供 `native/` 与 `regionlab/` 调用。
- `compare.py` 用 `compiler/` 的参考解释器和 `formal/` 的 Lean 核心形参考实现作逐帧对照。

## 构建与运行

在仓库根目录执行测试：

```sh
cargo test --manifest-path pipeline/Cargo.toml
```

构建后可直接运行命令行入口：

```sh
cargo build --release --manifest-path pipeline/Cargo.toml
./pipeline/target/release/faux-pipeline <制品目录> <脚本.json> [--control <会话脚本.json>] [--facts] <本体模块> [--mods <模组模块>…]
```

在仓库根目录运行一致性用例的逐帧对照：

```sh
python3 pipeline/compare.py
```

## 当前状态

可运行的一致性用例已全部与参考解释器逐帧一致；示范游戏加模组的组合对照已跑完一部分，其余组合仍在运行。详细进度见 [docs/src/status.md](../docs/src/status.md)。
