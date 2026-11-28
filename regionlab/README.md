# 区域混合执行实验（`regionlab/`）

本目录研究同一个函数内部原生代码与解释器按区域混合执行的开销与代码体积，实测区域边界穿越成本及不同预编粒度下的体积膨胀。

## 与其他目录的关系

- 依赖 `compiler/`（`fauxc emit`）、`pipeline/` 与 `native/`，从 `bench/` 和示范游戏生成核心形、多粒度区域变体与代码体积统计。
- 对应的理论代价模型与版本数量下界在 `formal-cost/` 中用 Lean 证明。

## 构建与运行

实验面向 Apple Silicon / macOS，Cargo 产物默认写入 `/tmp/regionlab-target`。在本目录执行：

```sh
./rebuild.sh
python3 measure.py
python3 summary.py
```

`rebuild.sh` 依次编译工具、生成基准与示范游戏的核心形、构建各区域变体并统计节点与体积。

## 当前状态

实验已给出结论：区域边界穿越本身开销很低，但为每个可打补丁节点预编版本会导致代码体积大幅膨胀，不采用；改为仅在函数边界和具名锚点预编版本，其余位置的补丁让所在函数改由解释器执行。详细进度见 [docs/src/status.md](../docs/src/status.md)。
