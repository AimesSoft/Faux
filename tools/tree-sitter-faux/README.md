# Faux 的 tree-sitter 文法

本目录包含 Faux（`.fx`）的 tree-sitter 语法定义、语法测试语料和高亮查询（`queries/highlights.scm`）。

## 环境与命令

需要 Node.js、C 编译器与 0.25 系列的 `tree-sitter` CLI。未安装 CLI 时可通过 Cargo 安装：

```sh
cargo install tree-sitter-cli --version '0.25.10' --locked
```

在本目录执行生成、测试、全量解析校验与高亮查询：

```sh
tree-sitter generate
tree-sitter test
find ../../std ../../demo/src -name '*.fx' -exec tree-sitter parse --quiet {} +
tree-sitter query queries/highlights.scm ../../demo/src/mods/symbiosis.fx
```

## 范围与局限

`tree-sitter.json` 将 `.fx` 扩展名、`source.faux` 作用域与 `queries/highlights.scm` 关联。语法树区分顶层声明、类型、字段、绑定、控制流、匹配分支、表达式、补丁子句与选择器，并将条件头与普通表达式分开，避免把 `if ready {` 的块误读成结构体字面量。

这份文法面向编辑器高亮与结构导航，不替代编译器：圆括号与方括号内部按嵌套记号保留，不严格校验参数或实参列表；换行续接规则也未覆盖 `fauxc` 的全部边界情形。代码能否通过检查以 `fauxc` 为准。
