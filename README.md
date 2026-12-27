<h1 align="center">
  <img src="docs/assets/faux.svg" width="100%" alt="Faux">
</h1>

<p align="center"><strong>Faux 是一门面向内生可扩展性与持续演化的通用编程语言。</strong></p>

<p align="center">Faux is a general-purpose programming language for building intrinsically extensible and continuously evolvable software.</p>

<p align="center">
  <a href="README.en.md">English</a> ·
  <a href="https://aimessoft.github.io/Faux/">在线文档</a> ·
  <a href="examples/README.md">示例</a> ·
  <a href="docs/src/status.md">当前状态</a> ·
  <a href="docs/src/evolution.md">演化路线</a>
</p>

你写了一个结算函数。半年后，有人想在订单满 100 时免运费。原来的函数里只有一次普通的 `shipping(items)` 调用，没有给这条规则预留回调。

在 Faux 里，这一次调用就可以成为扩展点。扩展和主程序用同一门语言编写。编译器检查扩展能看到哪些变量、参数和返回值是否匹配。加载器把选定的扩展与主程序组合起来，再开始运行。

> **早期开发中**　今天可以编写、组合和检查扩展，比较新旧版本对已有扩展的影响。运行中升级程序、迁移状态与挂起任务仍是设计目标。详见[当前能力与限制](docs/src/status.md)。

## 给一次调用加上新规则

主程序 [`checkout.fx`](examples/checkout/checkout.fx) 按件数计算运费。两件商品的运费是 6。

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

扩展 [`free_shipping.fx`](examples/checkout/free_shipping.fx) 只选中 `total` 里对 `shipping` 的调用。

```fx
module free_shipping : any
use checkout.total

patch waive_shipping on total at call shipping {
    around(items) -> i32 {
        if host.subtotal >= 100 { 0 } else { next(items) }
    }
}
```

`shipping` 只接收件数。补丁可以通过 `host.subtotal` 读取调用处的订单金额，低于门槛时用 `next(items)` 继续原来的计算。其他地方调用 `shipping` 的行为保持不变。

### 在本地运行

安装 Rust 工具链后，在仓库根目录执行以下命令。

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc

./compiler/target/release/fauxc run examples/checkout/checkout.fx \
  --call checkout.main --frames 0

./compiler/target/release/fauxc run examples/checkout/checkout.fx \
  --mod examples/checkout/free_shipping.fx --call checkout.main --frames 0
```

两次调用分别返回 **106** 和 **100**。`--frames 0` 表示调用入口后立即退出。这个程序只依赖自动引入的 `std.core`。试着把小计改为 `99`，两次都会得到 `105`。还可以[运行兼容性检查](examples/checkout/)，看看把这次调用直接展开后，旧补丁会怎样。

## 扩展如何跟上程序的变化

| 问题 | Faux 提供的机制 |
| --- | --- |
| 只改函数内部的一处计算，怎样找到它？ | [选择器与宿主变量](docs/src/mods/selectors.md)把补丁绑定到语法节点和作用域里的名字。 |
| 新需求需要多存一个字段怎么办？ | [类型扩展](docs/src/mods/extending-types.md)与代码补丁可以一起分发，加载时合并检查。 |
| 主程序重构后，旧扩展还适用吗？ | [`fauxc api` 与 `fauxc compat`](docs/src/reference/compiler.md)记录声明和锚点的版本关系，报告兼容性问题。 |
| 扩展执行失败，前面的写入怎么办？ | [事务与故障](docs/src/tour/faults.md)规定一个模拟步内的回滚范围和提交时机。 |
| 加载扩展后，哪些代码还能用原生版本？ | [混合执行](docs/src/overview.md)核对预编译代码依赖的条件，符合条件的入口继续运行原生代码，其余可交给 VM。 |

## 从普通程序到完整应用

- [计算器](conformance/general/calculator)用模块状态保存寄存器，扩展添加字段并改变递增规则。
- [标准库示例](examples/README.md)展示文本、统计、随机、路径和体素计算，也可以直接给标准库函数写补丁。
- [《潮庭》](docs/src/game/playing-tidegarden.md)把这些机制放进完整游戏，展示多个扩展、可挂起任务和原生代码协作。游戏程序按需引入 [`std.game`](std/game.fx)。[语言与框架分层](lang/语言与框架.md)说明框架和运行器各自负责什么。

## 深入实现

| 方向 | 入口 |
| --- | --- |
| 语言与工具 | [编译器](compiler/) · [标准库](std/) · [编辑器与文档工具](tools/) · [设计稿](lang/) |
| 编译与执行 | [加载管线](pipeline/) · [执行形](exec/) · [中间层](mid/) · [运行时](runtime/) · [字节码 VM](vm/) · [原生后端](native/) |
| 语义与验证 | [规范](spec/README.md) · [Lean 核心语义](formal/) · [对照前端](formal-front/) · [代价模型](formal-cost/) · [已验证的范围](docs/src/verification.md) |
| 测试与性能 | [一致性测试](conformance/) · [随机测试](fuzz/) · [基准](bench/) · [解释器实验](asmlab/) · [区域版本实验](regionlab/) |
| 应用与宿主 | [示范游戏](demo/) · [跨平台外壳](shell/) · [文档构建](docs/BUILDING.md) |

构建 `fauxc` 后，可以用 Python 3 跑通用语言用例。完整测试还需要[构建会话动态库](conformance/README.md)。[构建文档](docs/BUILDING.md)需要 mdBook 和 mdbook-mermaid。

```sh
python3 conformance/run.py 'general/*'
mdbook build docs
```
