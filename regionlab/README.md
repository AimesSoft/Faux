# 区域拆分实验

这个实验比较函数内不同粒度的代码拆分。它用四个通用内核和流处理中的六处编辑，检查把整数改为下一个值后，拆开的区域与完整函数是否产生相同状态和故障。流处理输入有 32 个通道。每次新建临时目录，历史实验数据保持原样。

在仓库根目录执行 `bash regionlab/rebuild.sh`。需要离线 Cargo 缓存、Python 3、clang 和 nm。Linux 还使用 size，macOS 还使用 xcrun llvm-objdump。构建目录使用 `CARGO_TARGET_DIR`，未设置时为 `/tmp/regionlab-target`。脚本打印结果目录。

程序从本次编译的定义图和执行步选取修改位置，在生成的 LLVM IR 中应用同一处字面量修改。每组用 clang -O3 生成五份本机动态库。

|变体|生成方式|
|---|---|
|sealed|修改前的完整函数|
|ideal|修改后的完整函数|
|shared|沿定义图的父节点逐层拆分|
|hybrid|同一循环内只有一个编辑时合并循环内的部分层次|
|dedicated|只拆分所选位置|

所有变体都以原生入口执行。正常预算时要求修改生效，另用预算 15 对照故障类别、语义位置与提交状态。结果目录中的 `nodes.csv` 和 `census.json` 记录本次生成的程序中有原生符号的应用函数、节点和按符号统计的机器码字节数。各修改目录的 `sizes.json` 记录拆分位置与动态库代码段大小，`results.jsonl` 和 `faults.jsonl` 记录执行结果。Rust 驱动使用开发构建，短运行的耗时仅供排错。

`fixture-core`、`products`、`variants` 和 C19 相关记录保存早期实验的数据。旧的 Apple Silicon 量具与上述重建相互独立。两种交付配置的稳态和跨后端计数见[变更开销实验](../bench/evolution/README.md)。
