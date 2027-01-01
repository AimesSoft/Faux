# 运行中采用新版本

活实例在工作边界切换程序版本。已接纳的工作按开始时的版本执行完毕，不迁移活动调用栈；新版本只对后续接纳的工作生效。

## 工作边界与故障语义

一次同步调用，或一个任务从启动到最终退出，构成一项工作。

- 工作在接纳时绑定当时的 `version` 与 `generation`，整个执行过程（包括挂起后的恢复段）都沿用该版本。
- 同步调用返回，以及任务每次 `yield` 或结束时，提交本段的状态写入、打印输出和外部请求。
- 执行过程中发生故障（如除零、整数溢出或访问失效位置），当前段的托管写入、输出、外部请求和换版申请一并回滚；此前已提交的状态和已采用的程序版本不受影响。已经发出的外部 I/O 不自动回滚，需由应用核对。

## 准备、预演与采用

在 `faux-live` 中，从变更到生效分为准备、可选预演和采用三步。

1. **预检（可选）**：`checkEdits` 按指定版本检查编辑数组，返回变更、影响报告和候选定义，不生成增量代码，也不替换当前持有的计划。
2. **准备**：`prepare` 根据编辑数组或带版本的 `Change` 生成新版本，完成 AOT 选版和增量代码生成（JIT 或字节码），产出绑定当前实例与代次的计划。再次调用 `prepare` 会丢弃上一份未采用的计划。
3. **预演（可选）**：`preview` 在隔离副本上试运行状态迁移并返回结果快照，不改动线上状态。
4. **采用**：`adopt` 在没有阻塞者时迁移最新已提交的状态，将实例切换到候选版本并递增 `generation`。

### 计划过期与阻塞

下面的 `store.fox` 包含一次故障调用、一次状态写入和一个会挂起的任务。

```fx
// store.fox
module store : sim

var total: i32 = 2
fn tick() { total += 1 }
fn bad() { tick(); total = 1 / (total - total) }
task wait() { yield; tick() }
```

依次执行故障调用、预演、普通提交、挂起任务和排空后再采用：

```sh
faux-live build store_app store.fox
faux-live --profile interpreter run store_app <<'JSON'
{"op":"call","entry":"store::bad"}
{"op":"prepare","change":[{"add":"module newunit : sim\nfn convert(n:i32) -> i32 { n * 10 }"}],"migration":[{"convert":["store::total","store::total","newunit::convert"]}]}
{"op":"preview"}
{"op":"call","entry":"store::tick"}
{"op":"adopt"}
{"op":"call","entry":"store::wait"}
{"op":"prepare","change":[{"add":"module newunit : sim\nfn convert(n:i32) -> i32 { n * 10 }"}],"migration":[{"convert":["store::total","store::total","newunit::convert"]}]}
{"op":"adopt"}
{"op":"drain"}
{"op":"adopt"}
{"op":"snapshot"}
JSON
```

各步结果如下：

1. `store::bad` 返回 `Fault`，`total` 回滚保持为 `2`。
2. `preview` 返回 `Previewed`，隔离视图中的 `store::total` 为 `20`（线上仍为 `2`）。
3. `store::tick` 提交后 `total` 变为 `3`。因为 `preview` 绑定了预演时的状态修订号，随后调用 `adopt` 返回 `Stale`。
4. `store::wait` 返回 `Suspended`。重新 `prepare` 后直接 `adopt`，因仍有挂起任务，返回 `Blocked` 并列出 `blockers`。
5. `drain` 按旧版本恢复 `store::wait`，`total` 变为 `4` 且任务结束。再次用原计划 `adopt` 返回 `Adopted`，`generation` 变为 `1`。
6. `snapshot` 显示 `store::total` 为 `40`（对最新已提交值 `4` 执行转换）。

因为流中包含 `Fault`、`Stale` 和 `Blocked` 行，进程会继续执行完所有行并在结束时返回非零退出码。只要没有做过 `preview` 且 `generation` 未变，准备期间提交的普通工作不会使计划过期，采用时直接继承最新已提交数据。

### 后台准备

向 `prepare` 传入 `"background": true` 时，变更检查在当前线程完成，选版和增量代码生成（JIT 编译或解释指令降级与优化）在后台线程进行。准备期间原实例继续用旧版本接纳请求。

```jsonl
{"op":"prepare","background":true,"change":[{"add":"module alt : sim\npatch change on notebook.score { replace(n) { n + 5 } }"}]}
{"op":"call","entry":"notebook::score","args":[1]}
{"op":"ready"}
{"op":"finish"}
{"op":"adopt"}
```

- `prepare` 立即返回 `Preparing` 和影响报告。
- `ready` 返回布尔值，表示后台线程是否完成。
- `finish` 等待后台完成并在实例线程核对链接，返回 `Prepared`。若实例在后台准备期间已自行换版，后续 `preview`、`trial` 或 `adopt` 返回 `Stale`，并立即释放过期计划引用的代码。

## 排空旧工作与解除阻塞

存在以下任一情况时，`adopt` 返回 `Blocked` 并在 `blockers` 中逐项说明：

- 仍有挂起或排队中的任务、子任务或定时动作；
- 宿主仍持有旧版返回的闭包编号，或通过宿主接口持有的外部借用、资源租约；
- 持久化状态或已提交事件中仍可达属于旧版本的闭包，且未在迁移中丢弃；
- 存在未结算的外部 I/O 操作号（`std.io`）。

`Blocked` 不自动重试，也不会修改实例状态。解除阻塞后可用原计划再次调用 `adopt`。

- **手动排空**：调用 `drain` 推进一次挂起或排队工作。
- **限时排空并采用**：调用 `{"op":"drainAndAdopt","timeoutMs":30000}` 在期限内暂停接纳新工作，按原版本恢复旧任务，完成后用最新已提交数据迁移并采用。期限用尽返回 `Blocked`；若旧任务恢复段发生故障，返回 `Fault`，已提交的进展保留，排除原因后可重试。等待期间命令行流不能处理下一行，需要同时释放宿主闭包时应分步使用 `drain`、`releaseClosure` 和 `adopt`。
- **释放宿主闭包**：`call` 或 `snapshot` 返回函数值时，运行器将其编码为 `{"$closure": 编号}` 并在实例内保留环境。使用完毕后用 `closures` 查看未释放编号，用 `{"op":"releaseClosure","id":编号}` 释放。释放后原编号变为 `Stale`。仅查看根和组件类型而不产生闭包编号时，使用 `roots`。`preview` 中的候选闭包显示为 `{"$closure": null}`，预演结束后即丢弃，不占用宿主闭包编号。

## 状态迁移

仅修改函数实现，或给结构新增带纯默认值的字段时，无需编写迁移规则：实例沿用已有状态和有效位置，新增字段自动取默认值，不重跑原有模块初值。

源码工程中用 `amount was qty: i32` 写明的同类型字段改名也直接沿用旧值。

当状态根改名、结构或组件重构、其他字段改名、单位换算或删除已有根与字段时，在 `prepare`（或程序内的 `request_migration`）中提供 `migration` 数组：

| 操作 | 语义 |
| --- | --- |
| `{"relocate": ["旧声明", "新声明"]}` | 一对一重定位状态根、组件类型或记录声明，递归迁移兼容字段并保留未删字段的活位置。根与所含记录一起迁移时须分别列出。 |
| `{"relocateField": ["旧布局", "旧字段", "新字段"]}` | 字段改名。要求旧名在目标布局已移除、新名在源布局不存在且未同时丢弃。记录或组件同时改名时仍写旧布局名。 |
| `{"convert": ["旧声明", "新声明", "候选版本的函数"]}` | 用候选版本的一元纯函数按值转换旧数据。组件按每次安装分别转换。转换后原有位置句柄失效。 |
| `{"discard": "旧声明"}` | 显式丢弃已撤下的状态根或该类型的全部组件安装（实体本身保留）。 |
| `{"discardField": ["旧布局", "字段"]}` | 显式丢弃被删字段的数据，并解绑该字段内保存的旧闭包。 |
| `{"initialize": "目标根"}` | 放弃目标根的旧数据和旧位置，按目标模块初值重新初始化。 |

迁移遵循以下约束：

- **原子性**：转换函数故障或外部取消时，候选写入全部作废，保留旧版本、旧状态和 `generation`。
- **纯度与隔离**：`convert` 只接受候选版本的纯函数，迁移期间禁止实际外调，也不接受匿名函数作为独立入口。
- **所有权与有序键**：`convert` 的旧布局与输入参数不能包含 `unique struct`（包括空容器元素或未激活枚举分支）；普通记录与 `unique struct` 不能直接互换；表键为记录或枚举时，转换参数须保留原字段或变体声明顺序，否则即使表为空也会返回 `Blocked`。
- **重名处置**：将归档根或组件迁回已被占用的名称时，须在同一计划中显式 `discard` 或移走当前占用者。

## 命名试验分支

准备计划后，可以用 `trial` 创建隔离的试验分支，在不动线上状态的前提下验证候选版本：

```jsonl
{"op":"trial","name":"check","replay":[{"entry":"readings::measure","args":[2],"result":{"Ok":10}}]}
{"op":"trialCall","name":"check","entry":"readings::sample","args":[2]}
{"op":"trialSnapshot","name":"check"}
{"op":"promote","name":"check"}
```

- 试验分支禁用真实外调和真实磁盘存档，外部调用只能由 `replay` 记录按顺序逐项匹配（核对入口、实参及可选的 `layout` 与 `schema`）。缺失或不匹配时返回 `Unavailable`，且该分支不能再提升。
- 重放不能复制闭包或 `unique struct`（包含容器和表键内）；签发唯一资源的外调仅记录宿主故障 `Err` 时可消费。
- 分支的写入不进入线上实例；线上在试验期间仍可继续处理工作。
- 调用 `promote` 时，运行器复核原计划的代次与版本，**在最新的线上已提交状态上重新执行迁移**并采用，随后关闭该分支。若线上代次已变、分支自行改过版本，或分支重放失败，则不能提升。不需要分支时用 `discardTrial` 丢弃。

完整重放示例见仓库中的 `examples/evolving/trial.md`。

## 检查点与跨进程恢复

`checkpoint` 在已排空的实例边界保存模块状态、发布代次、状态修订号、已结算的程序请求结果和任务/I/O 计数。它与 `std.shell` 的磁盘存档用途不同：检查点绑定 `execution_id` 且要求实例完全排空。

在保存检查点前，必须先排空挂起任务、释放宿主闭包和借用，且不能有未取走的输出、宿主请求、存档请求或可见窗口内的已发布事件，否则返回 `Blocked`。检查点不保存活动调用栈、旧进程句柄、宿主闭包编号和未采用的计划，JSON 嵌套深度上限为 1040 层。

恢复时，将同一 `execution_id` 的应用目录与检查点传给 `faux-live resume`。`interpreter` 与 `jit` 策略之间可以互相恢复，用 `republish` 重建的全量 AOT 目录也可恢复同一检查点。

```sh
faux-live build initial examples/evolving/self_edit.fox
faux-live --profile interpreter run initial <<'JSON'
{"op":"call","entry":"notebook::change_after_wait","args":[9]}
{"op":"drain"}
{"op":"export","dir":"edited"}
{"op":"checkpoint","path":"saved.json"}
JSON
faux-live --profile jit resume edited saved.json <<'JSON'
{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::score","args":[1]}
JSON
```

上述命令在仓库根目录运行，使用 `examples/evolving/self_edit.fox`（若本机无 LLVM ORC，可将第二条命令的 `--profile jit` 改为 `--profile interpreter`）。恢复后实例的 `generation` 为 `1`，`notebook::status` 返回 `"Adopted"`，`notebook::score(1)` 返回 `11`。若把 `saved.json` 传给版本不符的 `initial` 目录，`resume` 会拒绝恢复。

下一节 [程序自我修改与再次发布](self-edit.md)
