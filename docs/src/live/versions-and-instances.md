# 实例与程序版本

程序逻辑与运行中的执行状态分开管理。**程序版本**描述不可变的定义图；**变更**记录绑定到特定基础版本的编辑；**实例**持有独立的运行状态、任务、发布代次和采用计划。

## 程序版本与变更

可再次编辑的发布物（`Release`）保留有序模块的语法树、未织入的核心形制品、语言与格式版本、基础模块数以及引入来源记录。版本号（`version`）是对规范编码后的定义计算的摘要，不依赖机器码地址、执行形符号或运行数据。

因为发布物保留了完整语法与类型绑定，脱离原始源码工程和编译缓存后，仍可查询定义、应用新变更或重新构建原生镜像。

**变更**（`Change`）由基础版本号和编辑数组组成，形式为 `{"base": "<版本号>", "edits": [...]}`。它可以脱离单个实例保存、传递给其他实例，或按显式顺序与其他变更合并。

| 编辑项 | 作用 |
| --- | --- |
| `{"add": "模块源码"}` | 追加一个模块源码，或与同批 `remove` 配合整体替换同名基础模块 |
| `{"module": 语法树}` | 追加结构化模块语法树，无需文本解析器 |
| `{"remove": "模块名"}` | 撤回已有扩展模块；撤回基础模块须在同批提供同名新模块 |
| `{"remove": "模块::函数"}` | 删除一个没有别处使用的普通函数或方法，其余声明不变 |
| `{"rename": "模块::旧名", "to": "模块::新名"}` | 给普通函数或方法改名并改写全部引用，声明的来源不变 |
| `{"patch": "模块::名", "target": "模块::定义", "key": "位置", "op": "...", "value": ...}` | 在目标函数或节点施加 `add`、`scale`、`replace`、`atLeast` 或 `atMost` 修改；`key` 省略或写 `"$entry"` 时作用于入口 |
| `{"revise": "模块::定义", "body": ...}` | 在原词法环境中替换函数体、子句体、匿名函数体、条件、状态初值、形参默认值、字段默认值、变体回退或登记实参 |
| `{"signature": "模块::定义", "declaration": "fn 名(…) -> …"}` | 改写函数、方法、接口或登记回调的声明头，函数体另用 `revise` 修订。补丁的通知头写作 `around(…)` |
| `{"confirm": "模块::定义", "callers": ["模块::声明"]}` | 改签名以后，确认列出的声明中没有改写的旧用法按新签名解释 |
| `{"retarget": "模块::子句", "target": "模块::定义", "key": "位置"}` | 将已有子句显式移到另一目标位置 |

名称相同但引入来源不同的声明不会自动重新绑定。撤回仍被其他模块或子句依赖的定义，或者类型、效果、捕获不兼容，都会在派生阶段返回冲突，不产生新版本。

## 实例与发布代次

一个程序版本可以创建多个互不干扰的**实例**。每个实例独占自己的模块状态根、挂起任务与子任务、宿主闭包表、输出与请求出箱、待采用计划和**发布代次**（`generation`）。

- 新实例从模块初值和 `generation = 0` 启动。
- 每次成功采用新版本（`Adopted`），该实例的 `generation` 加 1，并延续已有运行状态。
- 即使回退到先前运行过的同一程序版本，也是一次新的发布，`generation` 继续递增。
- 采用计划绑定创建它的实例、准备时的 `generation` 和 `version`。把计划交给另一个实例返回 `Invalid`；原实例已推进代次或版本变化时，旧计划返回 `Stale`。

只有源码中公开的普通函数与任务可以作为实例的工作入口。内部补丁层与匿名函数实现不能直接作为根入口调用。

下面的 `counter.fox` 演示在同一实例上连续采用两份扩展，其中第二份修改第一份新增的函数。

```fx
// counter.fox
module counter : sim

var count: i32 = 0
fn amount() -> i32 { 1 }
fn tick() -> i32 { count += amount(); count }
```

构建应用目录并以交互方式运行（构建方法见 [`faux-live` 参考](../reference/faux-live.md)）：

```sh
faux-live build app counter.fox
faux-live --profile interpreter run app <<'JSON'
{"op":"call","entry":"counter::tick"}
{"op":"prepare","change":[{"add":"module extra : sim\nfn stride() -> i32 { 2 }\npatch use_stride on counter.amount { replace() { stride() } }"}]}
{"op":"adopt"}
{"op":"call","entry":"counter::tick"}
{"op":"prepare","change":[{"add":"module revise : sim\npatch change_stride on extra.stride { replace() { 5 } }"}]}
{"op":"adopt"}
{"op":"call","entry":"counter::tick"}
{"op":"prepare","change":[{"remove":"extra"}]}
JSON
```

| 阶段 | `generation` | `counter::tick` 结果 | 说明 |
| --- | ---: | ---: | --- |
| 初版 | 0 | `1` | `count` 从 `0` 增至 `1` |
| 采用 `extra` 后 | 1 | `3` | 沿用 `count = 1`，本次加 `2` |
| 采用 `revise` 后 | 2 | `8` | 沿用 `count = 3`，本次加 `5` |
| 单独撤回 `extra` | 2 | — | `prepare` 返回 `Conflict`，`revise.change_stride` 失去目标，原实例保持不变 |

若在同一条 `prepare` 中同时撤回 `extra` 和 `revise`，检查通过；采用后 `generation` 变为 `3`，`version` 回到初版，再次调用 `counter::tick` 返回 `9`。上例最后一行返回 `Conflict`，`faux-live run` 会打印全部 8 行结果后以非零状态退出。

## 执行身份

**执行身份**（`execution_id`）由逻辑版本号 `version` 与执行限额（`budget`、`fuel`、`depth`）共同计算。

逻辑编辑只改变 `version`；`jit` 与 `interpreter` 两种交付策略对同一版本和同一限额产生相同的 `execution_id`。从检查点恢复实例时，运行器核对 `execution_id` 是否一致。

## 工具分工：`fauxc run`、`fauxc compat` 与 `faux-live`

| 工具 | 输入 | 是否执行程序 | 版本变化与状态 | 适用范围 |
| --- | --- | --- | --- | --- |
| [`fauxc run`](../reference/compiler.md) | 源码 `.fox` 与 `--mod` | 用参考解释器执行 | 启动前固定模块集合，运行中不换版 | 开发期快速检查源码、验证补丁语义与推进帧 |
| [`fauxc compat`](../evolution.md) | `fauxc emit` 导出的旧/新版及扩展 JSON 制品 | 不执行 | 静态检查单个旧扩展绑定，不迁移状态 | 主程序升级前离线检查旧扩展制品兼容性 |
| [`faux-live`](../reference/faux-live.md) | 可编辑应用目录（`release.json` 与基础镜像）或归档 JSON | 用 AOT 与增量后端执行（`inspect`/`archive`/`republish` 除外） | 同一实例在工作边界采用新版本并保留或迁移状态 | 运行中更新、程序自修改、分支试验、检查点与重新发布 |

## 执行后端与复用条件

`faux-live` 在初始构建（`build`、`import`）或全量重新发布（`republish`）时，用本机 `clang`（可通过 `FAUX_CLANG` 指定）把当前版本的全部入口提前编译（AOT）为目标平台的动态库。未改动的基础版本直接执行 AOT 机器码，报告中的 `compiled` 与 `bytecode` 均为空，无需加载 LLVM ORC，也不启动解释器。

### AOT 复用条件

准备新版本时，装载器为每个基础 AOT 入口逐项核对前提，包括：

- 函数体、区域代码与生效补丁层序是否不变；
- 内联内容与直接调用边是否仍全部成立；
- 嵌入机器码的常量值与注册表条目是否未变；
- 涉及类型的布局、字段偏移、枚举变体顺序、ABI 形状与闭合条件是否未变；
- 声明效果、外部处理器、计算域、调用签名与计量方式是否一致；
- 同步调用环的恢复点要求：未进入调用环且无逻辑调用帧恢复点的入口，若因变更进入调用环则不能复用；拆环后带恢复点的入口仍可复用。

所有前提均成立的入口继续复用基础 AOT 镜像（列在报告的 `aot` 字段）。前提失效的入口（原因列在 `rejected`）以及新增加的入口进入增量集合，按运行策略交由 JIT 或解释器处理。

### JIT 条件（`--profile jit`）

- 构建时未启用静态运行时（未设置 `FAUX_STATIC_RUNTIME=1`，且目标不是 iOS、主机等默认静态平台）。
- 目标架构属于已接入的 LLVM 后端（`x86`、`x86_64`、`aarch64`、`arm`、`riscv64`）。默认策略在 Linux、macOS、Windows 和 Android 的动态构建上选择 `jit`。
- 运行时能够动态加载 LLVM ORC（LLJIT）共享库（按环境变量 `FAUX_LLVM` 或系统 `LLVM` / `LLVM-23..16` 查找）。
- 产生增量入口时，先在同一进程、同一基础镜像绑定的活动 JIT 批次池中查找前提、区域模式和恢复点均匹配的已有入口；命中则直接复用（`reused_jit`，`reused_from` 记录生成该批次的版本），否则即时编译新批次（`compiled`）。成功时 `bytecode` 必须为空。
- 若启用 `--profile jit` 且变更需要增量代码，但本机无法加载 LLVM 共享库，准备阶段返回 `Unavailable`，**不会静默降级为解释执行**，旧实例保持原样。

### 解释执行条件（`--profile interpreter`）

- 显式指定 `--profile interpreter`，或运行在禁用动态代码生成、静态链接（`FAUX_STATIC_RUNTIME=1`、iOS、主机等）或未接入 LLVM 目标的环境下。
- 不需要 LLVM ORC 运行时库。
- 未失效的入口仍走基础 AOT；仅新增和 AOT 失效的入口降级为字节码（列在 `bytecode` 字段），由 VM 解释执行，`compiled` 与 `reused_jit` 为空。

两种策略共用同一套类型检查、补丁组合、状态迁移和采用协议。端到端交付差分与回归验证在 Linux x86_64 上执行；iOS 等平台尚未做真机运行验证。此外，构建时可通过 `FAUX_STRUCTURED_ONLY=1` 省去文本解析器和内嵌标准库源码，使接收端仅接受结构化模块与变更，该选项与是否启用 JIT 互相独立。

下一节 [运行中采用新版本](adoption.md)
