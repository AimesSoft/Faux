# 系统概览

一个 Faux 程序由一个或多个模块组成。每个 `.fx` 文件定义一个模块。`use` 引入其他模块的声明，`std.core` 默认可用。

## 编译

`fauxc` 对源文件做语法分析和名称解析，检查类型、参数传递方式和控制流。运行程序时，用 `--call` 指定入口。用 `--mod` 指定参与本次编译和加载的扩展文件。扩展与主程序使用相同的语法和类型系统。

[编译器](reference/compiler.md)提供两种常用操作。`fauxc run` 用参考解释器执行程序。`fauxc emit` 为每个模块分别导出带类型的核心形制品，供装载器和其他工具使用。

## 组合扩展

`extend` 可以[增加结构字段或枚举变体](mods/extending-types.md)。`patch` 可以修改[函数](mods/patches.md)，或用[选择器](mods/selectors.md)修改函数内部的一处调用或表达式。

编译器在织入补丁之前解析选择器。制品记录目标节点、类型及补丁引用的局部变量。主程序升级后，可以用 [`fauxc compat`](evolution.md) 检查原有扩展的绑定是否仍然有效。

加载器合并类型，检查补丁的[组合顺序](mods/ordering-and-conflicts.md)和效果，并构建、冻结[注册表](mods/first-mod.md)。例如，两个扩展可能分别通过检查，合并时却要求同名字段具有不同类型。此时加载失败。

## 执行

模块顶层的 `var` 保留[会话状态](tour/module-state.md)。[计算域](tour/modules.md)决定模块能否访问这些状态。执行入口后，运行器还可以继续处理[任务](tour/tasks.md)。宿主负责提供输入、登记[外部函数](tour/extern.md)和处理已提交的请求。

公开工具 [`fauxc run`](reference/compiler.md) 在会话开始前确定扩展集合，[`fauxc compat`](evolution.md) 对编译制品做离线兼容性检查。开发版增加了可再次编辑的发布物、独立活实例、运行中采用新版本和程序自修改能力，可通过 [`faux-live`](reference/faux-live.md) 执行。详见[实例与程序版本](live/versions-and-instances.md)、[运行中采用新版本](live/adoption.md)和[架构设计（提案）](design-background.md)。
