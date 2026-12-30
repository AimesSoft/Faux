# 程序自我修改与再次发布

## 修改函数和调用位置

同一次工作始终使用同一版代码。下面的计数器用 `std.edit` 修改步长。每次从宿主调用一个函数，算一次独立的工作。

```fx
{{#include ../../../examples/evolving/counter.fox}}
```

依次调用 `advance()`、`set_step(4)`、`advance()`，返回值分别为 `1`、`1`、`5`。`set_step` 提交了新的函数体，随后调用的 `step()` 仍返回 `1`。下一次调用 `advance()` 时，`step()` 返回 `4`，原先的累计值保留。

再调用一次 `add_step(2)`。补丁 `extra::bonus` 只作用于 `advance` 中对 `step` 的那次调用。此后 `advance()` 返回 `11`，单独调用 `step()` 仍返回 `4`。

`revise` 接受带花括号的 Faux 函数体，需要文本前端。`call_to` 按限定名查找直接调用。没有匹配或匹配到多处时，`adjust` 返回 `Change.Conflict`。要修改函数入口，可用 `definition("counter::step").entry()`。

`submit()` 返回 `Request`。同一次工作中，已登记的请求处于 `Status.Pending`。后续工作可调用示例中的 `status()` 检查是否为 `Status.Adopted`。检查失败的变更不会排队。程序版本变化后，再使用旧的定义或位置会得到 `Stale`。

[示例源码](https://github.com/AimesSoft/Faux/blob/main/examples/evolving/counter.fox)和[执行测试](https://github.com/AimesSoft/Faux/blob/main/native/tests/typed_edit.rs)分别给出了程序和宿主调用顺序。

## 编辑源码工程

要直接编辑 `.fox` 文件，可用 `faux-pipeline release project build` 将源码工程随应用发布。接收方用 `checkout` 签出草稿，修改后用 `preview` 检查，再用 `publish` 发布。如果其他人已发布新版本，`merge` 可以把旧草稿与当前版本做三方合并。合并生成新草稿，仍需显式发布。参见[源码工程示例](https://github.com/AimesSoft/Faux/blob/main/examples/evolving/project_cli.md)。

从旧工程签出草稿时，工具保留已有的 `.fx` 路径。新文件使用 `.fox`。重命名已有文件时，请同时更新工程清单。

## `std.program` 接口与边界

`std.program` 声明在 `sim` 域（源码见 `std/program.fox`）。所有查询只读取当前工作绑定的不可变版本，不会绕过工作边界直接改写正在运行的程序。

| 类别 | 函数 | 作用 |
| --- | --- | --- |
| 查询与观察 | `current_program() -> Text` | 返回当前工作绑定的版本号 |
| | `direct_calls(owner: Text, target: Text) -> [Text]` | 返回 `owner` 中直接调用 `target` 的位置键。两个参数都用限定名 |
| | `inspect_definition(id: Text) -> Text` | 查询定义、字段、成员或模块目录（`""` 查整个目录）的 JSON；检查失败返回含 `error` 的对象 |
| | `inspect_frames(region: Text) -> Text` | 返回当前所选实现的展开帧、后端、`implementationVersion` 和失效归因 |
| | `observe_field(id: Text, limit: i32) -> Text` | 申请对指定字段采样接下来 `1..256` 次成功提交的净变化，`0` 清除；本段提交后生效 |
| 构造与分析 | `patch_integer(id, target, site, operation, value) -> Text` | 构造修改整数结果的绑定变更（`operation` 为 `add`/`scale`/`replace`/`atLeast`/`atMost`） |
| | `build_change(edits: Text) -> Text` | 按当前版本检查编辑数组 JSON，返回绑定变更或冲突报告 |
| | `revise_definition(id: Text, body: Text) -> Text` | 用结构化 `editableBody` JSON 在目标声明的词法环境中重新检查并生成变更 |
| | `compose_changes(changes: [Text]) -> Text` | 按数组顺序合并绑定到当前版本的多份独立变更 |
| | `preview_edits(edits: Text, name: Text) -> Text` | 预检编辑数组，返回 `version`、`change`、`impact` 和候选定义 `candidate`，不生成代码也不申请采用 |
| | `analyze_change(change: Text) -> Text` | 计算已绑定变更的影响报告 |
| 文档工具 | `read_property(document: Text, pointer: Text) -> Text` | 按 JSON Pointer 读取属性；文本直接返回，其余返回 JSON |
| | `replace_property(document: Text, pointer: Text, value: Text) -> Text` | 用完整 JSON 值替换 JSON Pointer 指向的位置，返回新文档（最多 256 层） |
| | `quote_text(content: Text) -> Text` | 将任意文本编码为 JSON 字符串字面量 |
| 申请与结果 | `request_adoption(change: Text) -> i64` | 向当前工作登记采用申请，立即返回请求编号（票据） |
| | `request_migration(change: Text, migration: Text) -> i64` | 同时登记变更与状态迁移操作数组 JSON，返回请求编号 |
| | `adoption_result(request: i64) -> Text` | 查询票据结果 JSON（含 `status`、`error`、`blockers`、`generation`、`version`） |
| | `forget_result(request: i64)` | 本段提交后释放该票据结果；释放后查询返回 `Unknown`，但不取消等待中的采用 |

### 结算规则

- 调用 `request_adoption` 或 `request_migration` 后，同一工作内查询 `adoption_result` 始终返回 `Pending`。
- 申请只在发起工作成功提交，且其自身的挂起段与子任务全部退出后才尝试结算。
- 发起工作若发生故障回滚，未提交的申请一并丢弃，不触发换版。
- 结算时若版本不符或代次已变化，票据记为 `Stale`；存在其他阻塞者记为 `Blocked` 并列出 `blockers`，不会自动重试；迁移或采用通过则记为 `Adopted` 并推进 `generation`。

## 用 `self_edit.fox` 复现完整流程

仓库中的 `examples/evolving/self_edit.fox` 演示了程序在运行中给自己增加补丁的过程。关键部分如下：

```fx
module notebook : sim
use std.program.*

var ticket: i64 = 0
var last_report: Text = ""
var observed: Text = ""

fn score(n: i32) -> i32 { n + 1 }
fn report() -> Text { last_report }
fn outcome() -> Text { adoption_result(ticket) }
fn status() -> Text { read_property(outcome(), "/status") }

fn apply(change: Text) -> i32 {
    last_report = analyze_change(change)
    ticket = request_adoption(change)
    observed = adoption_result(ticket)
    score(1)
}

fn revise(amount: i32) -> i32 {
    apply(patch_integer("extra::bonus", "notebook::score", "$entry", "add", amount))
}
```

`score(1)` 初始返回 `2`。`revise(3)` 构造给 `notebook::score` 入口加 `3` 的补丁 `extra::bonus`，分析影响、申请采用，随后在**同一次调用结束前**再次调用 `score(1)`。

以下命令在仓库根目录执行，假定已按 [`faux-live` 参考](../reference/faux-live.md) 构建并将 `faux-live` 加入 `PATH`。构建过程需要本机 `clang`。

### 1. 同一次工作看到旧版，后续调用看到新版

```sh
faux_root=$(pwd)
work=$(mktemp -d)
cd "$work"

faux-live --cache "$work/cache" build initial "$faux_root/examples/evolving/self_edit.fox"
faux-live --cache "$work/cache" --profile interpreter run initial <<'JSON'
{"op":"call","entry":"notebook::revise","args":[3]}
{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::score","args":[1]}
{"op":"call","entry":"notebook::report"}
{"op":"report"}
{"op":"export","dir":"derived"}
JSON
```

`build` 输出的报告中，`compiled` 与 `bytecode` 均为空，所有入口都在 `aot` 中。

运行流的前三行结果依次为：

| 行 | 操作 | `result` | `start.generation` → `generation` | 说明 |
| --- | --- | --- | --- | --- |
| 1 | `notebook::revise(3)` | `2` | `0` → `1` | 函数内调用 `score(1)` 仍按旧版返回 `2`；请求提出时 `observed` 为 `Pending`；工作结束结算后才切换至新版 |
| 2 | `notebook::status` | `"Adopted"` | `1` → `1` | 票据已结算并采用 |
| 3 | `notebook::score(1)` | `5` | `1` → `1` | 后续调用按新版计算 `(1 + 1) + 3 = 5` |

第 4 行返回程序自己查询的影响报告，`affected` 包含 `notebook::score`。第 5 行 `report` 列出当前选版：在 `--profile interpreter` 下，只有 `notebook::score` 进入 `bytecode`，其余未受影响的入口保留在 `aot`；若改用 `--profile jit`（需要本机 LLVM ORC），`notebook::score` 进入 `compiled` 且 `bytecode` 为空。

第 6 行 `export` 将基础 AOT 镜像与包含 `extra::bonus` 的当前 `release.json` 一起写入 `derived` 目录。此时原 `initial` 目录内容保持不变。

### 2. 挂起任务中的版本边界

`self_edit.fox` 中的任务 `change_after_wait` 在 `yield` 前调用 `revise(amount)`，恢复后再调用 `score(1)`：

```fx
var after_resume: i32 = 0
task change_after_wait(amount: i32) {
    let before = revise(amount)
    yield
    after_resume = score(1) + before
}
```

在 `initial` 上运行该任务并排空：

```sh
faux-live --cache "$work/cache" --profile interpreter run initial <<'JSON'
{"op":"call","entry":"notebook::change_after_wait","args":[9]}
{"op":"call","entry":"notebook::status"}
{"op":"drain"}
{"op":"snapshot"}
{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::score","args":[1]}
JSON
```

- 第 1 行返回 `Suspended`，`generation` 仍为 `0`。
- 第 2 行 `notebook::status` 返回 `"Pending"`，因为发起任务尚未退出。
- 第 3 行 `drain` 恢复任务：恢复段仍使用旧版，`score(1)` 仍得 `2`，`after_resume` 写入 `4`。任务结束后采用请求结算，`generation` 推进至 `1`。
- 第 4 行快照中 `notebook::after_resume` 为 `4`，第 5 行状态为 `"Adopted"`，第 6 行 `notebook::score(1)` 返回 `11`。

### 3. 导出后继续修改与再次发布

`export` 写出的 `derived` 目录自包含完整可编辑定义。即使删除原 `self_edit.fox` 和编译缓存，仍可以查询刚增加的补丁 `extra::bonus` 并继续修改其中的常量 `3`。

继续在上面的 `$work` 目录中执行（需要 Python 3）：

```sh
faux-live inspect derived extra::bonus > bonus.json
python3 - <<'PY' > edit.jsonl
import json
with open("bonus.json") as f:
    info = json.load(f)
literal, = [s for s in info["sites"] if s["op"] == {"lit": {"v": 3}}]
edit = {"patch": "further::adjust", "target": info["id"],
        "key": literal["key"], "op": "replace", "value": 8}
change = {"base": info["version"], "edits": [edit]}
score = {"op": "call", "entry": "notebook::score", "args": [1]}
for action in [score, {"op": "prepare", "change": change},
               {"op": "preview"}, {"op": "adopt"}, score,
               {"op": "archive", "path": "portable.json"},
               {"op": "export", "dir": "updated"}]:
    print(json.dumps(action))
PY
faux-live --cache "$work/cache" --profile interpreter run derived edit.jsonl
faux-live --cache "$work/cache" republish updated fresh
faux-live --cache "$work/cache" --profile interpreter report fresh
faux-live --cache "$work/cache" --profile interpreter run fresh <<'JSON'
{"op":"call","entry":"notebook::score","args":[1]}
JSON
```

支持本机 LLVM ORC 时，可将上面 `run derived` 的 `--profile interpreter` 改为 `--profile jit`，结果相同。

- 新进程打开 `derived` 时从初值和 `generation = 0` 开始，不会恢复上一个进程的堆、任务、票据或 JIT 地址；运行器根据 `derived/release.json` 重新生成所需的增量实现。
- 第 1 次调用 `notebook::score(1)` 直接返回 `5`。
- `prepare` 仅将 `extra::bonus` 中的字面量 `3` 替换为 `8`；`adopt` 后第 2 次调用 `notebook::score(1)` 返回 `10`。
- `archive` 写出不含机器码和运行状态的纯定义归档 `portable.json`。
- `republish` 以 `updated` 的当前版本作为新基础，保留原执行限额配置，在本机重建完整 AOT 镜像到 `fresh`。
- `report fresh` 中 `compiled` 与 `bytecode` 均为空，运行 `notebook::score(1)` 返回 `10`。

## 更多程序内编辑模式

`examples/evolving/self_edit.fox` 还包含以下用法（详细命令见仓库中的 `examples/evolving/self_edit.md`）：

- **定位并修改先前子句中的调用**：`adjust_use` 通过 `inspect_definition` 读取目标函数的 `/uses/0`，取出 `owner` 和 `key` 后再对其施加补丁。指针只对本次查询文档有效，跨版本位置由 `owner` 和 `key` 标识。
- **移植与局部改写结构化函数体**：`transplant` 从一个声明的 `/editableBody` 取出结构化函数体，用 `revise_definition` 在目标声明的词法环境中重新检查；`edit_text` 结合 `quote_text` 与 `replace_property` 改写函数体中的单个字面量，全程无需拼接源码。使用 JSON Pointer 时，成员名中的 `~` 写作 `~0`，`/` 写作 `~1`。
- **采用前预检与多变更合并**：`review` 调用 `preview_edits` 预先查看候选定义与冲突；`apply_batch` 用 `compose_changes` 按数组顺序合并绑定到同一基础版本的多份独立变更，合并失败时不申请采用。
- **同时修改代码与状态单位**：`examples/evolving/units.fox` 通过 `request_migration` 在同一请求中提交代码变更和状态转换函数，工作结束时对包括本段写入在内的最新数据执行转换。

## 脱离原运行平台的离线操作

`faux-live inspect`、`archive` 与 `republish` 直接读取应用目录中的 `release.json` 并重新验证定义图、类型与绑定，不装载原平台的动态库，也不需要原运行后端或 LLVM ORC：

```sh
faux-live inspect app
faux-live archive app current.json
faux-pipeline release edit current.json next.json edits.json
faux-live import updated next.json
faux-live report updated
```

- `archive` 导出的定义文件不包含机器码、目标平台信息或运行数据，可在其他机器上用 `faux-pipeline release` 检查或派生，再由 `faux-live import` 按默认运行配置构建新应用目录。
- 直接使用 `faux-live republish app rebuilt` 会保留原目录中的 `budget`、`fuel` 和 `depth` 配置，并在构建机上生成全量 AOT 镜像。构建或重新发布原生镜像仍需要本机 `clang`。

参见 [`faux-live` 命令参考](../reference/faux-live.md)。
