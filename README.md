# Faux

Faux 是一门面向内生可扩展性与持续演化的通用编程语言。

主程序和扩展使用同一套类型系统。扩展可以用 `extend` 为已有类型添加字段，用 `patch` 修改函数或函数内的表达式。扩展在加载时与主程序合并。

Faux 处于早期开发阶段，语言和制品格式尚未稳定。

[文档](https://aimessoft.github.io/Faux/) · [语言规范](spec/README.md) · [实现状态](https://aimessoft.github.io/Faux/status.html) · [English](README.en.md)

## 从源码构建

使用 Rust 和 Cargo，在仓库根目录执行以下命令。

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc
```

生成的可执行文件为 `compiler/target/release/fauxc`。用法见 [`fauxc` 命令参考](https://aimessoft.github.io/Faux/reference/compiler.html)和[示例](examples/)。

## 测试

```sh
cargo test --locked --manifest-path compiler/Cargo.toml
```

跨实现测试见[一致性测试集](conformance/)。
