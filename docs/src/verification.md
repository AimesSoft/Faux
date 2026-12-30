# 正确性验证

Faux 用 Lean 4 描述部分核心语义并证明其性质。Rust 参考实现、虚拟机和原生后端还通过一致性测试与差分测试进行比较。

## 核心模型

[`formal/`](https://github.com/AimesSoft/Faux/tree/main/formal) 包含核心模型、证明及核心形参考执行器。已研究的性质包括位置在编辑后的有效性、任务挂起与恢复、故障回滚，以及补丁的组合与类型检查。

以表项的别名为例。删除表项后再插入相同的键，即使值也相同，原来的别名仍然失效。运行时需要记录这次删除，单凭当前的键和值无法判断位置是否连续存在。相关语言规则见[位置与别名](tour/places.md)。

[织入检查](https://github.com/AimesSoft/Faux/blob/main/formal/Faux/Core/WeaveCheck.lean)中的定理各有适用前提。形式模型尚未完整覆盖表层语法、开放类型的组合和全部优化。

## 对照实现

- [`formal-front/`](https://github.com/AimesSoft/Faux/tree/main/formal-front) 提供 Lean 对照前端，可以比较两个前端是否接受同一个输入，以及拒绝时报告的规则和位置。
- [`formal-cost/`](https://github.com/AimesSoft/Faux/tree/main/formal-cost) 研究预编译版本的选择及其代价。模型中的结论依赖给定的代价假设。
- [`conformance/`](https://github.com/AimesSoft/Faux/tree/main/conformance) 包含跨实现的一致性用例。差分测试检查给定程序和输入下的返回值、状态变化、输出与故障。

现有证明不覆盖整个 Rust 实现、LLVM 生成的原生代码或全部后端之间的交互。

Linux x86_64 上的测试覆盖运行中换版、程序自修改、状态迁移、交付差分（全量 AOT 与 `jit`/`interpreter` 增量逐帧对照）、768 组有界交错和 3,500 组计数器边界测试。

`formal/Faux/Evolution.lean` 只形式化了零参整型计数器、词法调用与 `replace` 的简化模型，且未在验收环境中完成 Lean 机器校验。iOS 等平台尚未做真机运行验证。
