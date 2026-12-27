# 第一个补丁

你维护一个结算程序。新需求是订单满 100 免运费，单独查询运费时仍要报原价。下面先运行主程序，再给它装一个扩展。全过程只需要 Rust 工具链和 [Faux 仓库](https://github.com/AimesSoft/Faux)。

## 编译命令行工具

在仓库根目录执行以下命令。后面的命令也在同一目录下运行。

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc
```

## 运行主程序

打开 `examples/checkout/checkout.fx`。`shipping` 收取 4 的基础运费，每件另加 1。`total` 把商品小计和运费相加。

```fx
{{#include ../../examples/checkout/checkout.fx}}
```

```sh
./compiler/target/release/fauxc run examples/checkout/checkout.fx \
  --call checkout.main --frames 0
```

在编译统计之后可以看到返回值 **106**。`--call` 指定入口函数，`--frames 0` 让程序在调用完成后退出。这个程序只用了默认引入的 `std.core`。

## 选中一次调用

打开 `examples/checkout/free_shipping.fx`。扩展从 `checkout` 模块引入 `total`，把补丁目标限定在这个函数内部调用 `shipping` 的位置。

```fx
{{#include ../../examples/checkout/free_shipping.fx}}
```

`shipping` 的参数里只有件数。扩展通过 `host.subtotal` 可以读取调用位置的订单小计。达到门槛时，它直接返回零运费。否则，`next(items)` 让计算继续。

```sh
./compiler/target/release/fauxc run examples/checkout/checkout.fx \
  --mod examples/checkout/free_shipping.fx --call checkout.main --frames 0
```

这次返回 **100**。主程序没有改动，加载时多选了一个扩展。

## 试一试

改动 `main` 里的表达式，分别运行带扩展和不带扩展的命令。

| 表达式 | 只运行主程序 | 加载扩展 |
| --- | ---: | ---: |
| `total(99, 2)` | 105 | 105 |
| `total(100, 2)` | 106 | 100 |
| `total(101, 2)` | 107 | 101 |
| `shipping(2)` | 6 | 6 |

最后一行直接在 `main` 里询价，绕开了 `total` 里的调用位置。

如果把运费计算直接写进 `total`，订单金额可以完全不变，扩展却找不到原来的调用。想看看工具如何报告这类变化，请继续读[从可扩展到可演化](evolution.md)。更多选中代码的方式见[选择器](mods/selectors.md)。
