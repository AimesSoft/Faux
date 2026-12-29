# 常见问题

## 如何运行一个源文件？

下面的命令调用 `hello.fx` 中的 `hello.main`。`--frames 0` 让运行器在入口返回后结束。完整源码见[快速入门](quick-start.md)。

```sh
fauxc run hello.fx --call hello.main --frames 0
```

## 扩展需要主程序预留接口吗？

[函数补丁](mods/patches.md)可以直接指定已有函数。只想改一处调用时，可以用[选择器](mods/selectors.md)定位。编译器检查目标、参数、返回值，以及补丁引用的局部变量。

## 多个扩展修改同一个函数会怎样？

可以组合的补丁按[顺序约束](mods/ordering-and-conflicts.md)排列。`around` 补丁通过 `next` 调用下游。交换两个补丁的顺序可能改变结果。顺序约束成环时，加载失败。

## 主程序更新后怎样检查原有扩展？

运行 [`fauxc compat`](evolution.md) 检查旧版制品引用的声明、参数与锚点。多个扩展还需要一起加载并运行测试。兼容性检查无法判断业务结果是否正确。

## 运行中可以更换扩展吗？

公开版的 `fauxc run` 在启动会话时固定扩展集合，更换扩展需要重新加载程序。

在开发版中，[`faux-live`](reference/faux-live.md) 和原生交付实例支持在工作边界准备、预演并采用新版本，延续或显式迁移已有状态，不中断已接纳的旧工作，也支持程序通过 `std.program` 自行申请更新。详见[运行中采用新版本](live/adoption.md)和[程序自我修改与再次发布](live/self-edit.md)。

## `fauxc run`、`fauxc compat` 和 `faux-live` 有什么区别？

- [`fauxc run`](reference/compiler.md) 用参考解释器直接运行源码与 `--mod` 扩展，运行期间不换版。
- [`fauxc compat`](evolution.md) 对 `fauxc emit` 导出的旧/新版及扩展制品做离线静态兼容性检查，不执行程序。
- [`faux-live`](reference/faux-live.md)（开发版）面向可再次编辑的原生发布物，维护活实例，支持运行中采用新版本、试验分支、检查点恢复、程序自修改与离线归档/重新发布。

## 提前编译的程序还会用到解释器吗？

可能。在公开版中，原生后端仍有未覆盖的执行路径，即使没有扩展也可能回退到 VM。

在开发版中，基础发布物要求全量 AOT 覆盖，未修改时不启动 JIT 或解释器。采用变更后，装载器逐项核对每个 AOT 入口的函数体、内联、常量、类型布局和调用环恢复点等前提：前提仍成立的入口继续复用 AOT，失效和新增入口在 `--profile interpreter`（或禁用动态代码生成的静态构建）下交由 VM 解释执行，在 `--profile jit` 且具备 LLVM ORC 时即时编译为机器码。详见[实例与程序版本](live/versions-and-instances.md#执行后端与复用条件)。
