# Faux 文档

Faux 是一门面向内生可扩展性与持续演化的通用编程语言。

假设一个结算函数调用了 `shipping(items)`。即使作者当时没有预留回调，扩展也能选中这一次调用，读到结算函数里的订单金额，决定是否免运费。主程序和扩展都写在 `.fx` 文件里，编译器检查它们之间的类型与作用域关系。

[运行第一个补丁](quick-start.md)　·　[当前状态](status.md)　·　[从可扩展到可演化](evolution.md)

## 从哪里开始

- **第一次写 Faux**　从[值与变量](tour/values-and-variables.md)开始，读到[用标准库写小程序](tour/using-std.md)。普通程序可以用 `module … : any`，无需引入游戏框架。
- **修改已有程序**　文档里把主程序称为“本体”，把独立分发的扩展包称为“模组”。从[第一个模组](mods/first-mod.md)开始，或直接查看[如何选中一次调用](mods/selectors.md)。
- **理解一个版本如何影响下一个版本**　读[从可扩展到可演化](evolution.md)，再查阅[编译器命令](reference/compiler.md)。
- **了解执行方式**　读[系统概览](overview.md)、[设计背景](design-background.md)与[正确性验证](verification.md)。
- **开发游戏**　从[游戏框架、实体与组件](game/world-and-entities.md)开始，或在命令行和浏览器里[运行《潮庭》](game/playing-tidegarden.md)。

## 关于示例

仓库里的 `examples/checkout/` 包含结算程序和免运费补丁。`examples/` 还提供六个标准库示例程序以及三个直接扩展标准库的模组。书中的示例使用英文标识符，注释与示例文本使用中文。

查阅[标准库](reference/std.md)、[术语表](glossary.md)和[常见问题](faq.md)可以快速定位具体概念。
