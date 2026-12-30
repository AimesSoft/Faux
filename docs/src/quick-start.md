# 快速入门

## 构建编译器

构建 `fauxc` 需要支持 Rust 2024 edition 的工具链。在[仓库](https://github.com/AimesSoft/Faux)根目录执行以下命令。

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc
```

## 运行程序

Faux 源文件使用 `.fox` 后缀。在仓库根目录新建 `hello.fox`。

```fx
module hello : any

fn main() {
    print("Hello, world!")
}
```

```sh
./compiler/target/release/fauxc run hello.fox --call hello.main --frames 0
```

`fauxc run` 检查源码并用参考解释器执行。`--call hello.main` 指定入口函数，`--frames 0` 表示在入口返回后结束运行。

输出的最后三行如下。

```text
Hello, world!
null
运行到第 0 帧
```

第一行由 `print` 输出。`main` 没有返回值，命令行工具将其显示为 `null`。

## 模块与导入

每个 `.fox` 文件定义一个模块。`module hello : any` 中的 `hello` 是模块名，`any` 表示该模块可供不同计算域调用，不能访问会话状态。

`print` 由默认引入的 `std.core` 声明。其他标准库模块用 `use` 导入。`fauxc` 根据导入声明自动加载对应的标准库源码。

参见[模块与域](tour/modules.md)、[函数与传递方式](tour/functions.md)和[命令行参考](reference/compiler.md)。
