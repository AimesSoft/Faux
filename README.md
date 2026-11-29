# Faux

Faux 是一门支持在任意内部位置打补丁的编程语言。主程序（本体）提前编译为原生代码，模组以带类型的制品分发；在 iOS、游戏主机这类禁止运行时生成机器码的设备上，模组由解释器执行，同时仍能改写本体未预留回调的内部逻辑。不装模组时，本体与普通语言编译出的原生代码一样快；装上模组后，每一处变慢都能指到某个补丁具体破坏了哪条前提事实。游戏是它最主要的用途。

## 当前状态

参考实现已完成，可以编译并运行完整程序与模组。面向速度的第二档实现中，共享运行时与 LLVM 原生后端在示范游戏不装模组和只装改数据模组时已快于参考解释器；装入改代码的模组后，被改动函数改由快速解释器执行，整帧速度仍受快速解释器拖累。详细进度与各项数据见 [docs/src/status.md](docs/src/status.md)。

- **参考实现**：编译器 `fauxc`、未优化的参考解释器，以及浏览器、macOS 和 `wgpu` 原生外壳已完成。接口（`interface` / `impl`）、带约束的泛型与常量泛型、匿名函数、`linear` 断言、完整节点选择器，以及面向本体升级的 `fauxc api` 与 `fauxc compat` 均已实现。
- **共享运行时与 LLVM 原生后端**：运行时已按稠密编号、平铺记录页与共享区域接口重写。示范游戏《潮庭》不装模组时，原生后端每帧平均耗时在 M5 Pro 上为 0.13 ms（参考解释器 3.3 ms，约快 25 倍），在 Ryzen 5 5600G 上为 0.32 ms（参考解释器 7.4 ms，约快 23 倍），且“可被打补丁”本身不增加机器码开销。装入模组时，未改函数与只改数据的模组继续走原生，改代码的函数改由快速解释器执行并报告涉及的补丁与前提事实；原生与解释器混合执行在多组模组组合下与安全解释器逐帧一致，但装上全部模组时在 M5 Pro 上整帧为 6.2 ms，慢于参考解释器的 4.9 ms。可挂起任务仍走旧调用桥，iOS arm64 产物尚未在真机运行。
- **快速解释器**：由与指令集无关的处理段描述派生 C 代码，经 clang 编译为 arm64 和 x86-64 线程化解释器核心，两种架构均通过安全解释器对照，微基准上快于关闭 JIT 的 LuaJIT（约 1.4 到 6.6 倍）。完整程序上仍不够快：示范游戏加两个模组在 Ryzen 5 5600G 上整帧为 8.4 ms（参考解释器 10.9 ms），距离参考解释器五分之一的目标仍有较大差距；许多热函数尚未进入生成核心，手写汇编也未启用。
- **验证与形式化**：原生后端、快速解释器及两种架构的生成核心均以安全解释器为裁判做逐帧对照（含带任务的完整示范游戏）。Lean 4 核心语义证明、核心形参考实现、区域代价模型与对照前端保持既有结果，形式化工作目前暂停。
- **已定但未实现的设计调整**：已决定将实体、组件、查询、系统、阶段、帧与事件从语言内建移出为用语言写成的框架库，语言保留状态根、事务性步、协程、补丁与数据阶段等一般机制，现有写法大多保留；迁移尚未开始。
- **还没有的**：iPhone 真机验证；会话进行中热换模组及已有世界和任务的迁移；磁盘存档读写；GPU 着色器转译；语言与框架分层的迁移；装入改代码模组后的整体执行速度（取决于快速解释器）。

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
- `std/`：标准库接口声明，仅含 `std.core` 与 `std.shell`。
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
