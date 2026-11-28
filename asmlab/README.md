# arm64 汇编解释器实验（`asmlab/`）

本目录用于实验手写 arm64 汇编的解释器热区核心，测量不同寄存器分配、分派方式、指令编码、回边融合与短超指令在无 JIT 条件下的性能边界。实验细节与数据记录见 [实验结论.md](实验结论.md)、[续测结论.md](续测结论.md)、[复跑结论.md](复跑结论.md) 和 [测量表.md](测量表.md)。

## 与其他目录的关系

- 以 `vm/`、`exec/`、`runtime/` 的冻结源码快照为基础，在 `build/` 下独立打补丁编译，不修改原目录代码。
- 用 `exec/` 的安全解释器与 `bench/ref.lua`（`luajit -joff`）分别做语义对照和性能对照。

## 构建与运行

实验脚本面向 Apple Silicon / macOS，Cargo 产物默认写入 `/tmp/asmlab-target`。在本目录串行执行：

```sh
python3 build.py
python3 check.py
python3 edge.py
python3 measure.py --followup
```

计时步骤不要并行运行。

## 当前状态

手写汇编核心在七项微基准上全部快于关闭 JIT 的 LuaJIT，仅覆盖封闭热区样例，尚未并入 `vm/`，也没有在 iPhone 真机上运行。详细进度见 [docs/src/status.md](../docs/src/status.md)。
