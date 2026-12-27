<h1 align="center">
  <img src="docs/assets/faux.svg" width="100%" alt="Faux">
</h1>

<p align="center"><strong>Faux is a general-purpose programming language for building intrinsically extensible and continuously evolvable software.</strong></p>

<p align="center">
  <a href="README.md">简体中文</a> ·
  <a href="#try-a-patch">Quick start</a> ·
  <a href="https://aimessoft.github.io/Faux/">Docs (中文)</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#project-status">Project status</a> ·
  <a href="#explore-the-repository">Repository guide</a>
</p>

Imagine you ship a checkout function. Six months later, someone wants to waive shipping on orders of 100 or more. The original code calls `shipping(items)`. You never added a callback for that rule.

In Faux, **that particular call can be an extension point**. You write the application and its extensions in the same language. The compiler checks the patch against the code it targets, including the variables in scope. The loader combines the selected extensions with the application before execution.

## Try a patch

The application in [`checkout.fx`](examples/checkout/checkout.fx) charges a flat fee plus one unit per item.

```fx
module checkout : any

fn shipping(items: i32) -> i32 {
    4 + items
}

fn total(subtotal: i32, items: i32) -> i32 {
    subtotal + shipping(items)
}

fn main() -> i32 {
    total(100, 2)
}
```

An extension in [`free_shipping.fx`](examples/checkout/free_shipping.fx) selects the call to `shipping` inside `total`.

```fx
module free_shipping : any
use checkout.total

patch waive_shipping on total at call shipping {
    around(items) -> i32 {
        if host.subtotal >= 100 { 0 } else { next(items) }
    }
}
```

The shipping function only receives the item count. The patch can also read the subtotal in the caller through `host.subtotal`. Below the threshold, `next(items)` continues the original computation. Calls to `shipping` elsewhere keep their original behavior.

With a Rust toolchain installed, run these commands from the repository root.

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc

./compiler/target/release/fauxc run examples/checkout/checkout.fx \
  --call checkout.main --frames 0

./compiler/target/release/fauxc run examples/checkout/checkout.fx \
  --mod examples/checkout/free_shipping.fx --call checkout.main --frames 0
```

The first call returns **106**. The second returns **100**. Change the subtotal to `99` and both return `105`. The flag `--frames 0` exits after the entry call. This program uses only the automatically imported `std.core`.

[Run the compatibility checks](examples/checkout/) to see why inlining the shipping formula can break an extension even when the unpatched program still returns the same total.

## How it works

- **Target code by structure.** A [selector](docs/src/mods/selectors.md) can name a function, a call inside it or a particular expression. A patch can also ship with [type extensions](docs/src/mods/extending-types.md).
- **Track changes between releases.** [`fauxc api` and `fauxc compat`](docs/src/reference/compiler.md) track declarations and anchors across versions and report compatibility issues for existing extensions.
- **Commit a step or roll it back.** The [execution model](docs/src/tour/faults.md) defines which state changes and pending effects to discard when a simulation step fails.
- **Keep native code where it applies.** The loader checks the assumptions behind ahead-of-time compiled code. [Native code and the VM](docs/src/overview.md) can share a session without a JIT.

## Project status

Faux is in **early development**. Syntax, tooling and artifact formats can change. You can build, compose and check extensions today. Upgrading a running session and migrating suspended tasks are research goals. See the [current limitations](docs/src/status.md), [evolution roadmap](docs/src/evolution.md) and [verification scope](docs/src/verification.md).

The [calculator](conformance/general/calculator) shows how an extension can add state and change an operation. The [standard library examples](examples/) cover text, statistics, pathfinding and more. [Tidegarden](docs/src/game/playing-tidegarden.md) exercises the same mechanisms in a complete game. Applications opt into the [game framework](std/game.fx) with `use std.game.*`.

## Explore the repository

Most of the [manual](docs/src/introduction.md) and the design notes are in Chinese.

| Area | Start here |
| --- | --- |
| Language | [Compiler](compiler/) · [Library](std/) · [Tooling](tools/) · [Design](lang/) |
| Execution | [Loader](pipeline/) · [Execution IR](exec/) · [Mid-level IR](mid/) · [Runtime](runtime/) · [VM](vm/) · [Native backend](native/) |
| Semantics | [Specification](spec/README.md) · [Lean semantics](formal/) · [Reference frontend](formal-front/) · [Cost model](formal-cost/) |
| Testing | [Conformance](conformance/) · [Fuzzing](fuzz/) · [Benchmarks](bench/) · [Interpreter experiments](asmlab/) · [Region experiments](regionlab/) |
| Applications | [Tidegarden](demo/) · [Host shells](shell/) · [Documentation build](docs/BUILDING.md) |

Once `fauxc` is built, run the general language tests with Python 3. The [full suite](conformance/README.md) also needs the session library. [Building the manual](docs/BUILDING.md) requires mdBook and mdbook-mermaid.

```sh
python3 conformance/run.py 'general/*'
mdbook build docs
```
