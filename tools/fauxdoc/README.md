# Faux 参考文档生成器（`fauxdoc`）

`fauxdoc` 扫描 `.fx` 源码中的声明和 `///` 文档注释，按模块输出 Markdown 参考页。

## 运行方式

在仓库根目录执行测试与生成命令：

```sh
export CARGO_TARGET_DIR=/tmp/faux-editor-doc-target
cargo test --locked --manifest-path tools/fauxdoc/Cargo.toml
cargo run --locked --manifest-path tools/fauxdoc/Cargo.toml -- std tools/fauxdoc/out
```

命令行接收两个位置参数：输入路径（单个 `.fx` 文件或递归扫描的源目录）和 Markdown 输出目录。

## 输出与解析规则

- 每个模块按完整模块名生成一个文件（例如 `std.core.md`、`std.shell.md`）；遇到重复模块名或语法错误时直接报错并中止，不写出任何页面。
- 输出目录中已有的同名文件会被覆盖，其他文件保持不动。
- 词法分析与语法分析直接复用 `compiler/` 的实现，签名、默认表达式和字段类型保留源码写法。
- 只采集紧邻声明或字段正上方连续的整行 `///` 注释；空行、普通 `//` 注释或同一行的其他代码会断开关联。没有文档注释的声明仍会收录，空模块也会生成页面。
- 工具只做语法分析，不需要把被依赖的模块一并传入。
