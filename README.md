# Faux

Faux 是一门给游戏用的编程语言。目标形态是游戏本体提前编译为原生代码，模组以带类型的制品分发，在 iOS、游戏主机等不允许运行时生成机器码的设备上由解释器执行，并允许模组改写本体未预留回调的内部逻辑。

## 当前状态

目前已有完整的前端编译器、参考解释器和运行器，尚未开始性能优化与原生代码后端。

已经实现的部分：

- 编译器 `fauxc`：词法分析、语法分析、名字解析、类型检查、补丁绑定、静态织入、字节码指令生成。
- 参考解释器与运行器：按阶段和先后约束推进系统与任务，支持 `yield` 挂起与恢复、数据阶段构建、帧首检查点与整帧回滚、故障记录与原样重试、模组燃料计量、外壳票据核对。
- 验证与测试：128 个一致性测试用例全部通过；核心语义的部分性质已在 Lean 4 中完成机器检查证明；原生外壳已在 macOS 无 JIT 权限（Hardened Runtime、无额外 entitlement）进程中跑通。
- 示范游戏《潮庭》：本体与 8 个模组可在命令行、浏览器（WebAssembly）以及 macOS 原生外壳中运行。

尚未实现的部分：

- 快速解释器、紧凑字节码格式与校验器、LLVM 原生代码后端、按区域在原生代码与解释器之间切换。
- iPhone 真机上的实际验证。
- 会话进行中热换模组与已有世界/任务的迁移、磁盘存档读写、GPU 着色器转译。
- 部分表层特性：`interface`、带约束的泛型参数、匿名函数、`linear` 补丁断言、任意无名节点选择器。

当前参考解释器以清晰和正确为先，没有做过优化。在 [bench/README.md](bench/README.md) 的实测基线里，它在多数负载上比关闭 JIT 的 LuaJIT 慢 15 到 35 倍（`tasks` 约 9 倍）。更细的进度见 [docs/src/status.md](docs/src/status.md)。

## 代码示例

本体定义组件 `Health` 和扣血函数 `damage`（`combat.fx`）：

```fx
module combat : sim

component Health { hp: i32 }

fn damage(target: Entity, amount: i32) {
    guard alias health = target[Health]? else { return }
    health.hp = max(0, health.hp - amount)
}

fn demo() -> i32 {
    let hero = spawn(Health { hp: 20 })
    damage(hero, 10)
    if let h = hero[Health]? { h.hp } else { 0 }
}
```

模组在不改动本体源码的前提下，为 `Health` 增加带默认值的护盾字段，并用 `around` 包裹 `damage` 吸收部分伤害（`shield.fx`）：

```fx
module shield_mod : sim
use combat.{Health, damage}

extend Health { shield: i32 = 4 }

patch absorb on damage {
    around(target, amount) {
        guard alias health = target[Health]? else { return next(target, amount) }
        let blocked = min(health.shield, amount)
        health.shield -= blocked
        next(target, amount - blocked)
    }
}
```

分别在无模组和挂入 `shield.fx` 时运行 `combat.demo`：

```sh
./compiler/target/release/fauxc run std/core.fx combat.fx --call combat.demo --frames 0
# 返回值：10

./compiler/target/release/fauxc run std/core.fx combat.fx --mod shield.fx --call combat.demo --frames 0
# 补丁：shield_mod.absorb → combat.damage（整个声明）
# 返回值：14
```

## 构建与试用

编译命令行工具 `fauxc`（需要 Rust 工具链）：

```sh
cd compiler
cargo build --release
```

运行 128 个一致性测试（在仓库根目录执行，需要 Python 3）：

```sh
python3 conformance/run.py
```

在浏览器里运行示范游戏《潮庭》（需要 Node.js 及 Rust 的 `wasm32-unknown-unknown` 目标）：

```sh
rustup target add wasm32-unknown-unknown
cd demo/view
npm install
npm run build
```

构建完成后在浏览器打开 `demo/view/index.html`。

构建使用者文档站（需要 `mdbook` 与 `mdbook-mermaid`）：

```sh
mdbook build docs
```

## 目录说明

- `compiler/`：用 Rust 实现的编译器 `fauxc`、参考解释器、运行器与 WebAssembly 封装。
- `std/`：标准库接口声明（`std.core`、`std.shell`、`std.gfx` 与 `std.input`）。
- `docs/`：面向使用者的 mdBook 文档站。
- `lang/`：表层语法、核心形制品与第二档执行架构的设计稿。
- `spec/`：按编号整理的语义与运行政策参考规范。
- `formal/`：用 Lean 4 对核心语义部分性质做的机器检查证明。
- `conformance/`：128 个跨引擎一致性测试用例与测试驱动。
- `fuzz/`：随机性质测试与多模组语义回归驱动。
- `bench/`：参考解释器与 Rust、LuaJIT、Node 的性能基线与热点剖面。
- `tools/`：VS Code 扩展、tree-sitter 文法与参考文档生成器 `fauxdoc`。
- `shell/`：原生宿主外壳（`shell/apple/` 为 Apple 平台工程，`shell/wgpu/` 为基于 `wgpu` 的跨平台原生 GPU 渲染外壳与纯 Faux 3D 示例）。
- `demo/`：示范游戏《潮庭》本体、8 个模组以及浏览器表现层。

## 文档入口

- 使用者文档：[docs/src/introduction.md](docs/src/introduction.md)
- 当前状态：[docs/src/status.md](docs/src/status.md)
- 语义规范：[spec/README.md](spec/README.md)
- 设计稿：[lang/语言设计.md](lang/语言设计.md)、[lang/中间表示与执行.md](lang/中间表示与执行.md)、[lang/核心形.md](lang/核心形.md)
