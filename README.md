# Faux

Faux 是一门支持在任意内部位置打补丁的编程语言。主程序（本体）提前编译为原生代码，模组以带类型的制品分发；在 iOS、游戏主机这类禁止运行时生成机器码的设备上，模组由解释器执行，同时仍能改写本体未预留回调的内部逻辑。不装模组时，本体与普通语言编译出的原生代码一样快；装上模组后，每一处变慢都能指到某个补丁具体破坏了哪条前提事实。游戏是它最主要的用途。

## 当前状态

Faux 处于早期开发阶段，语言设计和工具链仍在变动，目前适合试用与评估，不适合用于生产项目。各模块的详细状态见 [docs/src/status.md](docs/src/status.md)。

- **可用**：编译器 `fauxc`（前端检查、补丁织入、本体升级兼容检查与制品导出）、参考解释器、浏览器（WebAssembly）及 macOS / `wgpu` 原生外壳（`shell/wgpu` 已统一接入 `interp`、`vm` 与 LLVM AOT `native` 三档执行后端、AOT 预编译制品包导出与零源码/零 `clang` 直载，以及一/二档互通的带票据校验与路径沙盒 `.fauxsave.json` 磁盘存档读写，保留状态、实体稳定键与定时器），以及示范游戏《潮庭》和配套模组。在苹果平台上，游戏本体可以静态链接为原生代码，模组在运行时作为数据装载、由解释器执行，不需要 JIT。
- **进行中**：面向实际运行速度的共享运行时、LLVM 原生后端与快速解释器。Region ABI v2 已扩充支持表现域、浮点、世界数组、同步外部调用与文本句柄，第二档管线也已补齐 `while`/`while let`、保留模组扩展字段的记录更新、`Set`/`Map`/`OrderedMap` 及标量 `match` 提前返回等语言特性；不装模组或只装改数据模组时，本体代码已可提前编译为原生代码或导出预编译制品包运行，装载模组不生成机器码；装入改代码模组时，被改动的函数交由快速解释器执行并报告涉及的补丁，但快速解释器在完整程序上的速度尚未优化到位，可挂起任务也尚未切到新的原生区域路径。
- **未实现与计划变动**：运行中热换模组与状态迁移、挂起任务栈跨进程持久化、GPU 着色器转译。

## 代码示例

本体定义组件 `Health` 和扣血函数 `damage`（`combat.fx`）：

```fx
module combat : sim
use std.game.*

struct Health { hp: i32 }
impl Component for Health {}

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

分别在无模组和挂入 `shield.fx` 时运行 `combat.demo`（下面省略了前面的编译检查摘要，只保留输出末尾的返回值与帧号）：

```sh
./compiler/target/release/fauxc run std/core.fx combat.fx --call combat.demo --frames 0
```

```text
10
运行到第 0 帧
```

```sh
./compiler/target/release/fauxc run std/core.fx combat.fx --mod shield.fx --call combat.demo --frames 0
```

```text
14
运行到第 0 帧
```

## 构建与试用

编译命令行工具 `fauxc`（需要 Rust 工具链）：

```sh
cd compiler
cargo build --release
```

运行一致性测试（在仓库根目录执行，需要 Python 3）：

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

- `compiler/`：用 Rust 实现的编译器 `fauxc`（前端检查、合并补丁、字节码与导出分发制品）、参考解释器、运行器与 WebAssembly 封装。
- `std/`：标准库模块，含 `std.core`、`std.game` 与 `std.shell`。
- `pipeline/`：装载管线，把分发制品链接、冻结静态数据、合并补丁，并转换成各后端共用的内部表示。
- `exec/`：各后端共用的内部执行表示，规定操作、顺序、故障和计费规则，附带一个安全解释器作对照。
- `runtime/`：供快速解释器和原生后端共用的运行时，负责世界存储、带失效检查的位置与整帧回滚，提供 Rust 和 C 接口。
- `vm/`：面向无 JIT 设备的快速字节码解释器与校验器。
- `native/`：基于 LLVM IR 的原生代码后端与逐帧对照验证驱动。
- `asmlab/`：解释器核心的实验与生成器；`asmlab/portable/` 由一份处理段描述生成 arm64 和 x86-64 的解释器核心，快速解释器以 `portable` 特性构建时使用它。
- `regionlab/`：函数内原生代码与解释器按区域混合执行的边界耗时与体积实验。
- `formal/`：Lean 4 核心语义证明与可执行分发制品参考实现。
- `formal-cost/`：用 Lean 4 证明的区域版本代价模型。
- `formal-front/`：用 Lean 4 编写的独立对照前端。
- `conformance/`：跨引擎一致性测试用例与测试驱动。
- `fuzz/`：随机性质测试、语法变异测试、空模组差分缩小与多模组语义回归驱动。
- `bench/`：参考解释器与 Rust、LuaJIT、Node 的性能基线与热点剖面。
- `shell/`：原生宿主外壳（`shell/apple/` 为 macOS / iOS 工程，`shell/wgpu/` 为基于 `wgpu` 的跨平台原生 GPU 外壳及其接口 `wgpu.gfx`、`wgpu.input`）。
- `tools/`：VS Code 扩展、tree-sitter 文法与参考文档生成器 `fauxdoc`。
- `spec/`：按编号整理的语义与运行政策参考规范。
- `lang/`：表层语法、分发制品格式与原生/解释器执行架构的设计稿。
- `docs/`：面向使用者的 mdBook 文档站。
- `demo/`：示范游戏《潮庭》本体、8 个模组以及浏览器表现层。

## 文档入口

- 使用者文档：[docs/src/introduction.md](docs/src/introduction.md)
- 当前状态：[docs/src/status.md](docs/src/status.md)
- 语义规范：[spec/README.md](spec/README.md)
- 设计稿：[lang/语言设计.md](lang/语言设计.md)、[lang/中间表示与执行.md](lang/中间表示与执行.md)、[lang/核心形.md](lang/核心形.md)
