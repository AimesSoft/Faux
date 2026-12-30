# Faux 的 tree-sitter 文法

本目录包含 Faux（`.fox`）的 tree-sitter 语法定义、语法测试语料以及编辑器查询文件：

- `grammar.js`：对齐 `compiler/src/{lexer,parser}.rs` 的 Faux 语法定义（支持 `interface` / `impl`、泛型约束与常量泛型、`was` 迁移标注、模块级 `var` 与类型状态 `values<T>`、声明形式 `form` 及用它写的声明、`escaping` / `sim` 函数类型与 `fn(...) { ... }` 闭包、`linear around`、全部 7 种补丁选择器、`#label:` 语句锚点与 `::<...>(...)` 类型和常量实参）。
- `queries/highlights.scm`：语法高亮查询（关键字、选择器、内建类型/值、操作符、文档注释与普通注释）。
- `queries/tags.scm`：符号定义与调用引用导航查询（`@definition.*` / `@reference.call`）。
- `queries/indents.scm`：花括号、圆括号、方括号与 `match` 分支缩进查询。
- `test/corpus/`：语法解析语料测试（`declarations.txt`、`interfaces_and_generics.txt`、`patches_and_closures.txt`）。

## 环境与命令

需要 Node.js、C 编译器与 0.25 系列的 `tree-sitter` CLI。未安装 CLI 时可通过 Cargo 安装：

```sh
cargo install tree-sitter-cli --version '0.25.10' --locked
```

在本目录执行生成、语料测试、全量 `.fox` 解析校验与查询验证（`generate` 产生的 `src/` 不提交；`tags` 要求本目录的上级目录写在 tree-sitter 配置的 `parser-directories` 里，配置用 `tree-sitter init-config` 生成）：

```sh
tree-sitter generate
tree-sitter test
find ../../std ../../examples ../../conformance ../../shell -name '*.fox' -exec tree-sitter parse --quiet {} +
tree-sitter query queries/highlights.scm ../../examples/checkout/free_shipping.fox
tree-sitter tags ../../examples/checkout/free_shipping.fox
tree-sitter query queries/indents.scm ../../examples/checkout/free_shipping.fox
```

## 范围与局限

`tree-sitter.json` 将 `.fox` 扩展名、`source.faux` 作用域与 `queries/highlights.scm`、`queries/tags.scm`、`queries/indents.scm` 关联。语法树区分顶层声明（含 `interface`、`impl`、`was`、模块状态）、类型与函数类型、泛型约束与常量泛型、字段、绑定、控制流、匹配分支、表达式与调用、语句级/表达式级锚点、补丁子句与全部选择器，并将条件头与普通表达式分开，避免把 `if ready {` 的块误读成结构体字面量。

`system`、`phase` 这样的形式名由库定义，不是关键字。文法把顶层不以声明关键字开头的 `名字 名字 …` 一律读作 `form_declaration`，其中的形式名和子句词按位置着色，所以别的库定义的形式不用改文法。下标里写的是类型还是值要由编译器判定，高亮按类型名大写的惯例区分。

这份文法面向编辑器高亮、缩进与结构导航，不替代编译器：圆括号与方括号内部按嵌套记号保留，不严格校验实参列表；换行续接规则也未覆盖 `fauxc` 的全部边界情形。代码能否通过检查以 `fauxc` 为准。
