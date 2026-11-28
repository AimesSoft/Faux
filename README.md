# Faux

Faux 是一门支持在任意内部位置打补丁的编程语言。主程序（本体）提前编译为原生代码，模组以带类型的制品分发；在 iOS、游戏主机这类禁止运行时生成机器码的设备上，模组由解释器执行，同时仍能改写本体未预留回调的内部逻辑。不装模组时，本体与普通语言编译出的原生代码一样快；装上模组后，每一处变慢都能指到某个补丁具体破坏了哪条前提事实。游戏是它最主要的用途。

## 当前状态

参考实现已完成，可以编译并运行完整程序与模组；面向速度的实现——装载管线、快速解释器、LLVM 原生后端——正在做，完整程序上还没有比参考实现快。详细进度与各项数据见 [docs/src/status.md](docs/src/status.md)。

- **参考实现**：编译器 `fauxc`、未优化的参考解释器，以及浏览器和 macOS 原生外壳已完成，138 个一致性测试全部通过。
- **快速解释器**：微基准里已有七项快于关闭 JIT 的 LuaJIT，但完整程序的整帧耗时尚未优化，正在改共享运行时的热路径；手写 arm64 汇编核心仍在独立实验中，尚未并入。
- **LLVM 原生后端**：已验证“可被打补丁”本身不带来额外机器码开销；去掉任务挂起的示范游戏已与对照解释器逐帧一致，含任务挂起的完整版本未做完，iOS 可执行文件已编出但未上真机。
- **原生与解释混合策略**：仅在函数边界和具名锚点预编原生版本，其他位置的补丁让所在函数改由解释器执行。
- **验证与对照**：核心语义在 Lean 4 中有 274 条机器检查的定理和引理，另有 Lean 写的制品参考实现、区域代价证明和对照前端与 Rust 交叉核对。
- **还没有的**：iPhone 真机验证；运行中热换模组与状态迁移；磁盘存档读写；GPU 着色器转译；`interface`、带约束的泛型、匿名函数、`linear` 断言和任意无名节点选择器。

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

运行 138 个一致性测试（在仓库根目录执行，需要 Python 3）：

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
- `asmlab/`：手写 arm64 汇编解释器热区实验（尚未并入 `vm/`）。
- `regionlab/`：函数内原生代码与解释器按区域混合执行的边界耗时与体积实验。
- `formal/`：Lean 4 核心语义证明与可执行分发制品参考实现。
- `formal-cost/`：用 Lean 4 证明的区域版本代价模型。
- `formal-front/`：用 Lean 4 编写的独立对照前端。
- `conformance/`：138 个跨引擎一致性测试用例与测试驱动。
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
