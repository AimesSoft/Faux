# 运行与发布工具 `faux-live`

> `faux-live` 位于开发分支（`evolution/full`）的 `native/` 包中，尚未进入公开 `main` 分支。

`faux-live` 用于构建可再次编辑的原生应用目录，并在同一进程中交互式执行工作调用、预检、预演、试验分支、运行中采用新版本、保存与恢复检查点、导出以及重新发布。

## 构建

在仓库根目录执行以下命令，将 `faux-live` 编译到 `native/target/release/`（构建依赖 Rust 2024 edition 工具链）：

```sh
cargo build --locked --release --manifest-path native/Cargo.toml --bin faux-live
```

- 构建或重新发布原生 AOT 镜像（`build`、`import`、`republish`）需要本机 `clang`（优先读取环境变量 `FAUX_CLANG`，否则从 `PATH` 查找）。
- 以 `--profile jit` 准备包含增量入口的版本时，需要动态加载 LLVM ORC（LLJIT）共享库（可通过环境变量 `FAUX_LLVM` 指定路径，否则按系统 `LLVM`、`LLVM-23` 至 `LLVM-16` 查找）。
- 需要 `sample.counts` 中的指令与跨界计数时，构建时增加 `--features faux-vm/count`。
- 构建期环境变量 `FAUX_STATIC_RUNTIME=1` 禁用动态库装载与 LLVM ORC；`FAUX_STRUCTURED_ONLY=1` 省去源码文本解析器与内嵌标准库源码，仅接受结构化模块与变更。

下文假定 `native/target/release` 已加入 `PATH`。

## 命令用法

```text
faux-live [--profile jit|interpreter] [--cache 目录] <子命令>
  build 应用目录 本体.fx… [--mods 扩展.fx…]
  import 应用目录 版本.json
  inspect 应用目录 [模块::定义]
  archive 应用目录 版本.json
  report 应用目录
  run 应用目录 [操作.jsonl]
  resume 应用目录 检查点.json [操作.jsonl]
  republish 应用目录 新目录
faux-live --help
```

全局选项 `--profile` 和 `--cache` 必须写在子命令之前。

### 全局选项

| 选项 | 含义 |
| --- | --- |
| `--profile jit\|interpreter` | 指定增量后端策略。省略时，动态构建在 Linux、macOS、Windows 和 Android 且目标架构已接入 LLVM（`x86`、`x86_64`、`aarch64`、`arm`、`riscv64`）时默认 `jit`，否则默认 `interpreter`。 |
| `--cache <目录>` | 指定 AOT 编译缓存目录，默认为系统临时目录下的 `faux-live-cache`。 |

AOT 复用、JIT 与解释执行的生效条件见[实例与程序版本](../live/versions-and-instances.md#执行后端与复用条件)。

### 子命令

| 子命令 | 行为与输出 | 依赖条件 |
| --- | --- | --- |
| `build 应用目录 本体.fx… [--mods 扩展.fx…]` | 检查源码、自动补齐标准库依赖、编译基础 AOT 动态库并导出到应用目录；标准输出打印交付报告 JSON。`--mods` 最多出现一次，其后所有文件均视为扩展模块。 | 需要本机 `clang` |
| `import 应用目录 版本.json` | 从 `archive` 或 `faux-pipeline release` 产出的纯定义 JSON 按默认限额构建基础 AOT 目录；标准输出打印交付报告 JSON。 | 需要本机 `clang` |
| `inspect 应用目录 [模块::定义]` | 读取目录中 `release.json` 的当前定义并输出检查 JSON。省略定义名时列出完整目录；支持 `模块::记录.字段`、`模块::枚举.变体` 与 `模块::*`。 | 仅读 `release.json`，不装载原平台镜像，无需 LLVM |
| `archive 应用目录 版本.json` | 从 `release.json` 导出不含机器码和运行状态的纯定义归档；输出 `{"version": ..., "path": ...}`。 | 仅读 `release.json`，不装载原平台镜像，无需 LLVM |
| `report 应用目录` | 装载基础镜像并按 `--profile` 校验平台、ABI 与当前选版，输出交付报告 JSON。 | 需要匹配的本机镜像；派生目录启用 `jit` 时需要 LLVM |
| `run 应用目录 [操作.jsonl]` | 装载应用目录并启动新实例（初值、`generation = 0`），逐行执行 JSON 操作。未指定文件时从标准输入读取。 | 同 `report` |
| `resume 应用目录 检查点.json [操作.jsonl]` | 核对检查点与目录的 `execution_id` 后恢复实例状态、代次与票据记录，随后逐行执行 JSON 操作。 | 同 `report`，`jit` 与 `interpreter` 可互通恢复 |
| `republish 应用目录 新目录` | 读取原目录 `release.json` 中的当前定义及原 `budget`、`fuel`、`depth` 配置，在本机重建全量 AOT 镜像到新目录；输出 `{"version": ..., "dir": ...}`。 | 仅读原 `release.json`；构建新镜像需要本机 `clang` |

应用目录包含清单 `release.json` 和内容寻址的基础共享库 `base-<摘要>.<扩展名>`。应用目录含本地可执行代码，只加载可信构建。

## 交互操作（JSONL）

`run` 和 `resume` 逐行读取 JSON 对象（忽略空行），以 `"op"` 字段区分操作。函数与定义名使用 `模块::定义` 形式（如 `notebook::score`）。

### 执行与排空

| `op` | 字段 | 作用 |
| --- | --- | --- |
| `call` | `entry`（必填），`args`（可选数组），`sample`（可选布尔） | 调用公开函数或任务。同步返回时状态为 `Returned`，挂起时为 `Suspended`。 |
| `drain` | `sample`（可选布尔） | 推进一次挂起或排队中的任务，返回 `Drained` 与推进计数。 |

### 查询与观察

| `op` | 字段 | 作用 |
| --- | --- | --- |
| `inspect` | `id`（可选，默认 `""`） | 在活实例上查询定义或字段，包含 `selectedImplementations` 与现场字段观察结果。 |
| `checkEdits` | `version`（必填），`edits`（必填数组），`name`（可选，默认 `""`） | 预检编辑数组并返回变更、影响与候选定义；不生成增量代码，不替换已有计划。版本不符返回 `Stale`。 |
| `observe` | `field`（必填），`limit`（必填整数） | 观察指定字段接下来 `1..256` 次成功提交的净变化，`0` 清除记录。 |
| `frames` | `region`（必填） | 查询当前所选实现的展开帧、后端、`implementationVersion` 和失效归因。 |
| `report` | — | 返回当前实例所用版本的交付报告。 |
| `roots` | — | 列出当前版本和代次的持久状态根、实体已安装组件及布局名；不复制值，不产生闭包编号。 |
| `snapshot` | — | 复制状态根与实体值，附加 `blockers` 与 `closures` 列表。包含函数值时会登记宿主闭包编号，使用后须释放。 |
| `closures` | — | 列出当前宿主尚未释放的闭包编号数组。 |
| `releaseClosure` | `id`（必填整数） | 释放指定宿主闭包编号。重复释放或编号无效返回 `Stale`。 |

### 计划、预演与采用

| `op` | 字段 | 作用 |
| --- | --- | --- |
| `prepare` | `change`（必填：编辑数组或 `{"base","edits"}` 对象），`migration`（可选数组），`background`（可选布尔） | 准备新版本计划，丢弃上一份未采用的计划。`background: true` 时在后台线程编译，返回 `Preparing` 和影响报告；同步模式返回 `Prepared`（含 `impact`、`report`、`blockers`）。 |
| `ready` | — | 查询后台准备线程是否完成，返回布尔值。 |
| `finish` | — | 等待后台准备结束，在实例线程核对链接并持有计划，返回 `Prepared`。 |
| `preview` | — | 在隔离视图中执行当前计划的状态迁移，返回 `Previewed` 与迁移后快照。预演后若有普通工作提交，原计划变为 `Stale`。 |
| `adopt` | — | 校验计划并无阻塞时迁移最新已提交状态、切换到新版本并递增 `generation`。 |
| `drainAndAdopt` | `timeoutMs`（必填整数） | 在指定毫秒期限内暂停新工作，按旧版恢复旧任务并尝试采用。等待期间流不能处理下一行。 |

### 试验分支

| `op` | 字段 | 作用 |
| --- | --- | --- |
| `trial` | `name`（必填非空且未占用的字符串），`replay`（可选外调重放数组） | 从当前计划创建隔离的命名试验分支，返回 `Started` 与候选报告。 |
| `trialCall` | `name`，`entry`，`args`（可选），`sample`（可选） | 在指定分支调用入口。 |
| `trialDrain` | `name`，`sample`（可选） | 在指定分支推进一次挂起任务。 |
| `trialReport` | `name` | 查询分支当前的交付报告。 |
| `trialFrames` | `name`，`region` | 查询分支当前所选实现的展开帧。 |
| `trialInspect` | `name`，`id`（可选） | 查询分支当前的定义或外调签名（`externalLayouts`）。 |
| `trialRoots` | `name` | 列出分支的根与组件布局名。 |
| `trialSnapshot` | `name` | 读取分支状态快照及分支内 `blockers`、`closures`。 |
| `trialRelease` | `name`，`id` | 释放分支内宿主持有的闭包编号。 |
| `promote` | `name` | 复核原计划后在最新线上状态上执行迁移并采用，成功后移除该分支。 |
| `discardTrial` | `name` | 关闭并丢弃指定试验分支。 |

### 持久化与发布

| `op` | 字段 | 作用 |
| --- | --- | --- |
| `checkpoint` | `path`（必填路径） | 在已排空实例上写出检查点 JSON 文件（最多嵌套 1040 层）。 |
| `export` | `dir`（必填目录） | 导出当前版本 `release.json` 与只读基础镜像副本到新目录。 |
| `republish` | `dir`（必填目录） | 以当前版本为新基础，在本机重建全量 AOT 应用目录。 |
| `archive` | `path`（必填路径） | 将当前逻辑定义编码为纯定义归档文件（最多嵌套 256 层）。 |

## 响应格式与状态

`run` 和 `resume` 对每条非空输入输出一行 JSON，包含以下通用字段：

| 字段 | 含义 |
| --- | --- |
| `line` | 输入行号（从 1 开始）。 |
| `status` | 本条操作的结果状态。 |
| `result` | 操作成功时的返回值。 |
| `error` | 操作失败时的说明文本；`Invalid` 且缺少本会话对象时另附 `input` 字段（`preparation`、`plan` 或 `trial`）。 |
| `blockers` | 状态为 `Blocked` 时列出阻塞原因。 |
| `fault` | 状态为 `Fault` 时记录 `kind`、`site`、`segment` 和 `frame`。 |
| `start` | 本行开始前的 `{"version": ..., "generation": ...}`。 |
| `version`、`generation` | 本行结算后的程序版本与发布代次。 |
| `output` | 本次取走的已提交 `print` 输出行数组。 |
| `requests`、`requestLayouts` | 按提交顺序取走的异步外调请求，以及逐项对应的参数与返回布局（用于按调用点重放）。 |
| `saves` | 本次产生已提交 `std.shell.write_save` 请求时附加的存档请求数组；命令行工具不自动替应用写盘。 |
| `sample` | `call`/`drain`/`trialCall`/`trialDrain` 设置 `"sample": true` 时附加，记录接纳时的 `version`、`generation`、`executionId`、`profile`、`input`、`intervalNs` 及 `counts`（未启用 `faux-vm/count` 时为 `null`）。 |
| `trial` | 分支操作附加的分支摘要，含 `name`、`version`、`generation`、`remaining` 和 `output`（分支已关闭时为 `closed: true`）。 |

### 失败状态与退出码

| 状态 | 含义 |
| --- | --- |
| `Conflict` | 变更语法、类型、补丁绑定、依赖或数据阶段检查失败。 |
| `Invalid` | 缺少前置会话对象（未先 `prepare`/`finish`/创建分支），或跨实例使用计划。 |
| `Stale` | 版本、代次、预演状态修订或闭包编号已过期。 |
| `Blocked` | 存在挂起任务、宿主闭包、外部借用、未结算 I/O 或不满足迁移/检查点前提。 |
| `Fault` | Faux 代码执行故障，本段托管写入回滚。 |
| `Failed` | 入口无效、迁移纯函数故障、JSON 解码或文件操作失败。 |
| `Unavailable` | 缺少所需后端（如 `jit` 缺少 LLVM ORC）或试验重放记录缺失/布局不匹配。 |
| `Cancelled` | 工作或采用被取消。 |

单行操作失败后，进程不会立即退出，而是继续处理后续输入行，便于检查原状态与恢复。只要会话中任意一行失败，`run` 或 `resume` 最终以非零退出码结束，并在标准错误报告失败项数。

## 交付报告字段

`build`、`import`、`report` 子命令以及交互中的 `report`、`prepare` 均输出交付报告，主要字段如下：

| 字段 | 含义 |
| --- | --- |
| `version`、`baseline` | 当前逻辑版本号与基础 AOT 镜像的原始版本号。 |
| `execution_id`、`profile` | 逻辑版本与执行限额的共同身份，以及当前策略（`Jit` 或 `Interpreter`）。 |
| `aot`、`aot_inlines` | 复用基础 AOT 镜像的入口集合，以及其中实际展开的内联函数映射。 |
| `compiled`、`reused_jit`、`reused_from` | 本次新即时编译的入口、从同进程活动批次池复用的 JIT 入口，以及复用批次最初生成的版本号。 |
| `bytecode` | 由 VM 解释执行的增量入口及其字节码指令数映射（`Jit` 策略下恒为空）。 |
| `rejected` | 淘汰的基础 AOT 候选及其失效前提（`fact`、`expected`、`observed`、`changes`、`revision_source`）。 |
| `revisions`、`revision_paths` | 相对基础版本增删改的定义修订，以及从失效前提追溯到修订的静态依赖路径。 |
| `compile_ns`、`prepare_ns` | 本次 JIT 编译耗时与总准备耗时（纳秒）。 |

## 与 `fauxc` 的区分

- 检查源码、导出核心形制品或以参考解释器单次运行，使用 [`fauxc`](compiler.md)。
- 对 `fauxc emit` 导出的旧/新版核心形制品做离线静态兼容性检查，使用 [`fauxc compat`](../evolution.md)。
- 在运行中持续采用变更、维护活实例状态、执行程序自修改、保存检查点或重新发布原生应用目录，使用 `faux-live`。

完整使用示例见[实例与程序版本](../live/versions-and-instances.md)、[运行中采用新版本](../live/adoption.md)和[程序自我修改与再次发布](../live/self-edit.md)。
