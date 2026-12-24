# Faux 参考文档生成器（`fauxdoc`）

`fauxdoc` 扫描 `.fx` 源码中的全部声明和 `///` 文档注释，按模块输出带目录与交叉链接的 Markdown 参考页，并自动生成总索引页 `INDEX.md`。

## 运行方式

在仓库根目录执行测试与生成命令：

```sh
export CARGO_TARGET_DIR=/tmp/faux-editor-doc-target
cargo test --locked --manifest-path tools/fauxdoc/Cargo.toml
cargo run --locked --manifest-path tools/fauxdoc/Cargo.toml -- std tools/fauxdoc/out
```

命令行支持传入 **1 个或多个**输入路径（单个 `.fx` 文件或递归扫描的源目录），最后一个位置参数为输出目录（完全兼容原有的 `<输入> <输出>` 两参数用法）：

```sh
cargo run --locked --manifest-path tools/fauxdoc/Cargo.toml -- std shell/wgpu/api demo/src /tmp/fauxdoc-out
```

## 输出与解析规则

- **完整语法覆盖**：词法分析与语法分析直接复用 `compiler/` 的实现，覆盖全部声明：
  - `struct` / `unique struct`（含 `extern`、`was` 声明与字段迁移、默认值、字段级 `///` 文档注释，以及它实现的接口；实现了 `std.game` 的 `Component` 或 `Event` 的结构另外注明是组件还是事件）
  - 模块级 `var`（类型、类型参数与约束、初值或 `= default`）
  - `enum`（含变体负载类型、具名字段、`else` 默认回退及变体级 `///` 注释）
  - `interface`（含关联类型、关联位置 `alias store`、方法签名与注释，以及本项目中对应 `impl` 的反向实现索引）
  - `impl`（含泛型参数与约束、常量泛型、`as` 实现别名、类型下标 `TypeIndex<T>`、关联类型绑定、关联位置与方法签名，自动过滤内部合成方法名）
  - `fn` / `task` / `action`（含 `extern`、`was`、泛型与常量泛型、`escaping fn` 函数类型、参数模式与默认值、`before`/`after` 顺序以及 `pure`/`nosuspend`/`touches` 断言）
  - `form`（登记到哪个注册表、各子句对应的字段和类型），以及用任何声明形式写的条目，例如 `phase update after input` 或 `system s in update { }`。条目按形式名标注，子句里的条目名链接到它们登记的地方
  - `registry`、`stage`、`define`、`generate`、`const`、`extend`、`patch`（含 `when`、`on`、`at` 完整结构选择器与 `@line:col`，以及 `linear around`/`around`/`before`/`after`/`map`/`replace`/`case`/`add`/`scale`/`at_least`/`at_most` 修改摘要）
- **目录与交叉链接**：每个模块页按声明类别分组并生成页内目录（TOC），同时基于全局符号表自动为同模块与跨模块的类型引用、泛型约束、`impl` ↔ `interface`、`extend` 目标与 `patch` 目标生成可点击链接。
- **跨库链接需要把库一起传入**：声明形式由库定义，输入里没有定义它的模块时（例如没有传入 `std`），条目照常列出，但子句里的名字不加链接。
- **总索引页 `INDEX.md`**：按模块名排序汇总所有模块链接、执行域（`sim` / `view` / `gpu` / `any`）、首段文档摘要以及按类别统计的声明速查表。
- **确定性与错误处理**：遇到重复模块名或语法错误时直接报错并中止，不写出任何页面；只采集紧邻声明、字段、变体或方法正上方连续的整行 `///` 注释，空行、普通 `//` 注释或同行其他代码会断开关联。
