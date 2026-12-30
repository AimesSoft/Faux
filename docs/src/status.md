# 当前状态

Faux 处于早期开发阶段。语言、标准库和制品格式尚未稳定。

## 编译器与发布工具

[`fauxc`](reference/compiler.md) 支持源码检查、扩展组合、制品导出和参考解释执行。`api` 和 `compat` 用于[版本兼容性检查](evolution.md)。

- `extend` 可以为结构添加字段，为枚举添加变体。
- `patch` 可修改函数、调用或表达式。`fauxc run` 在加载时织入补丁，会话启动后扩展集合固定。
- `fauxc run --call` 可通过 `--args` 传入同步函数的实参数组。
- [`faux-live`](reference/faux-live.md) 运行可再次编辑的发布物。[实例](live/versions-and-instances.md)可以在[采用新版本](live/adoption.md)时保留或迁移状态。程序也可以[修改自身并再次发布](live/self-edit.md)。
- 数据阶段暂不支持调用泛型函数。
- `case` 和数值修改补丁的 `when` 条件只支持本模块的 `bool` 常量。

## 执行后端

| 实现 | 用途 |
| --- | --- |
| 参考解释器 | 执行 `fauxc run`，提供对照结果 |
| 字节码虚拟机（VM） | 执行完整程序，或与原生代码混合执行 |
| LLVM 原生后端 | 将程序提前编译（AOT）为目标平台的机器码，在程序更新时复用仍有效的入口 |

原生后端与虚拟机共享运行时。

- `faux-live` 的基础发布物和重新发布版本要求全量 AOT 覆盖。版本变更后，前提仍成立的入口复用基础 AOT 镜像，失效与新增入口按 `--profile` 交由 LLVM ORC（`jit`）或 VM 字节码（`interpreter`）执行。构建期可通过 `FAUX_STATIC_RUNTIME=1` 禁用动态库装载与 JIT，通过 `FAUX_STRUCTURED_ONLY=1` 省去文本解析器。
- 混合执行与交付差分验证在 Linux x86_64 上完成。跨平台目标代码与静态入口在部分目标上做过离线编译检查，但 iOS 等平台尚未做真机运行验证。一般程序下的稳态额外耗时线性关系尚未证实。

## 标准库与宿主

[标准库](reference/std.md)提供文本、集合、数学和统计等模块。运行时还提供 `std.program`（程序自查询与采用申请）、`std.tasks`（结构化子任务与取消清理）和 `std.io`（文件、TCP 与时钟异步操作）。宿主在创建会话时登记[外部函数](tour/extern.md)。需要返回值的外部函数缺少实现时，调用会触发运行时故障。

磁盘存档可以保存模块状态和定时动作。活实例检查点（`faux-live checkpoint` / `resume`）可在已排空边界保存状态、代次与已结算请求结果并跨策略恢复。两者均不支持跨进程恢复正在挂起的任务调用栈。`gpu` 域尚未实现着色器转译（仅在 CPU 上测过无状态整数函数）。

[一致性测试集](https://github.com/AimesSoft/Faux/tree/main/conformance)用于检查各实现的可观察结果。Lean 模型和证明的适用范围见[正确性验证](verification.md)。
