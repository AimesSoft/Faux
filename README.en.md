# Faux

Faux is a general-purpose programming language for building intrinsically extensible and continuously evolvable software.

Applications and extensions share a type system. Extensions use `extend` to add fields to existing types and `patch` to modify functions or individual expressions. The loader combines the application and its extensions before execution.

Faux is in early development. The language and artifact format are subject to change.

[Documentation](https://aimessoft.github.io/Faux/) · [Specification](spec/README.md) · [Implementation status](https://aimessoft.github.io/Faux/status.html) · [简体中文](README.md)

## Building from source

With Rust and Cargo installed, run the following command from the repository root.

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc
```

The compiler executable is `compiler/target/release/fauxc`. See the [`fauxc` reference](https://aimessoft.github.io/Faux/reference/compiler.html) and [examples](examples/).

## Tests

```sh
cargo test --locked --manifest-path compiler/Cargo.toml
```

See the [conformance suite](conformance/) for tests shared across implementations.
