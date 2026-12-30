# 一个会给自己加分的程序

[self_edit.fox](self_edit.fox) 的 `score(n)` 初始返回 `n + 1`。`revise(3)` 使用 `std.program` 构造变更、分析影响并申请采用。该函数最后调用一次 `score(1)`。利用这个返回值可以检查本次工作是否一直执行原版本。

以下命令在仓库根目录开始，使用同一个 Bash 会话。构建机需要原生后端使用的 LLVM 工具和 Rust，示例第二步还用了 Python 3。应用目录含可执行代码，请只加载可信构建。

## 构建并申请采用

```sh
faux_root=$(pwd)
work=$(mktemp -d)
faux_live() {
    cargo run --quiet --locked --offline --manifest-path "$faux_root/native/Cargo.toml" \
        --bin faux-live -- --cache "$work/cache" "$@"
}
cd "$work"
faux_live build initial "$faux_root/examples/evolving/self_edit.fox"
faux_live inspect initial notebook::score
faux_live --profile interpreter run initial <<'JSON'
{"op":"call","entry":"notebook::revise","args":[3]}
{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::score","args":[1]}
{"op":"call","entry":"notebook::report"}
{"op":"report"}
{"op":"export","dir":"derived"}
JSON
```

`build` 的 `compiled` 和 `bytecode` 为空，所有入口都在 `aot` 中。每个 `run` 启动独立实例，逐行读取 JSON。也可以把操作保存为文件，执行 `faux_live run initial 操作.jsonl`。

前三项 `result` 依次为 `2`、`"Adopted"`、`5`。每行的 `start` 是开始时的版本和发布代次，行末的 `version` 和 `generation` 是工作结算后的值。请求提出时 `observed` 中的状态是 `Pending`。旧工作结束后才采用，所以第一个返回值仍为 `2`。`notebook::report` 返回程序自己查询的影响报告，`report` 操作则列出各入口的实际执行方式和失效原因。

每行的 `output` 给出本次取走的文本输出，`requests` 按提交顺序列出没有同步处理器的无返回值或返回空记录的外调，含 `call` 和 `args`。`requestLayouts` 与这些请求逐项对应，记录发送时的 `params` 和 `result` 布局。例如同一个泛型外调两次传 `1`，实参布局可以分别为 `["i32"]` 和 `["i64"]`。本次工作申请的变更在结算时生效，按 `start` 中的版本解释这些布局。故障不会把本次未提交的调用发给宿主。已经发生的外部 I/O 仍需应用核对。

将已提交的通知用于[分支重放](trial.md)时，按索引将每项的 `call` 写入 `entry`，保留 `args`，把 `requestLayouts` 的对应项写入 `layout`。无返回值或返回空记录的成功通知使用 `"result":{"Ok":{}}`。同步外调的结果仍须另行记录。包含闭包和唯一资源的请求不能这样复制到试验中。

## 程序自己修改先前子句中的一次调用

这次仍从 `initial` 开始。先引入函数 `scale` 和子句 `wrap`。随后 `adjust_use` 读取当前版本中的 `growth::scale`，沿 `/uses/0` 取出它唯一一次使用的拥有者和位置。程序用这两个值构造子句 `bonus::tip`，分析影响并申请采用。这条指针只用于本次查询的结果。调用处的身份由结果里的 `owner` 和 `key` 给出。

```sh
faux_live --profile jit run initial <<'JSON'
{"op":"call","entry":"notebook::compose","args":["[{\"add\":\"module growth : sim\\nfn scale(x:i32)->i32 { 2*x }\\npatch wrap on notebook.score { around(n) { scale(next(n)) } }\"}]"]}
{"op":"call","entry":"notebook::adjust_use","args":["bonus::tip","growth::scale","/uses/0",3]}
{"op":"call","entry":"notebook::score","args":[1]}
{"op":"call","entry":"growth::scale","args":[2]}
{"op":"call","entry":"notebook::compose","args":["[{\"remove\":\"growth\"}]"]}
{"op":"call","entry":"notebook::status","args":[]}
{"op":"call","entry":"notebook::compose","args":["[{\"remove\":\"growth\"},{\"remove\":\"bonus\"}]"]}
{"op":"call","entry":"notebook::score","args":[1]}
JSON
```

前两次申请仍分别返回旧评分 2、4。第三次调用读到新评分 7，单独调用 `scale(2)` 仍得 4。单独撤下 `growth` 时评分为 7，状态是 `Conflict`。同时撤下两个包的工作也返回 7，此后评分回到 2。换成 `--profile interpreter` 得到相同结果。测试还从导出的定义重建全量原生程序，对照评分和独立调用。

## 采用前查询候选定义

在 `initial` 上调用 `notebook::review`。它用 `std.program.preview_edits` 检查输入，第二个参数指定要在候选版本中查询的定义。空串表示查整个目录。

```sh
faux_live --profile interpreter run initial <<'JSON'
{"op":"call","entry":"notebook::review","args":["[{\"patch\":\"growth::twice\",\"target\":\"notebook::score\",\"op\":\"scale\",\"value\":2}]","growth::twice"]}
{"op":"call","entry":"notebook::score","args":[1]}
{"op":"report"}
JSON
```

第一项的文本结果包含工作使用的 `version`、可提交的 `change`、影响 `impact` 和新定义 `candidate`。此时评分仍为 2，也没有为候选生成代码。程序可以读取 `/change` 交给 `request_adoption`。若有歧义，先查看 `/selectors` 中各位置的来源、检查结果及 `targets`，明确选择后重新预检。冲突报告没有 `change`。

工具用 `{"op":"checkEdits","version":"…","edits":[…],"name":"growth::twice"}` 取得同一份报告。`Checked` 表示已取得报告，版本不符返回 `Stale`。预检编辑不会替换已有计划，也不依赖线上状态修订。查看迁移后的数据仍用 `prepare` 和 `preview`。

## 按顺序组合独立变更

两个作者分别为同一份发布物编制变更，给评分乘二和加三。`apply_batch` 把收到的变更文本数组交给 `std.program.compose_changes`。它核对每个基础版本，按数组顺序合并固定的编辑，检查整个组合。成功后，应用仍可查询影响、保存或申请采用。这里一次申请只推进一代。

在上面的工作目录中，分别为两种顺序启动初版。

```sh
faux_live inspect initial notebook::score > score.json
python3 - <<'PY'
import json
version = json.load(open("score.json"))["version"]
def change(name, op, value):
    return json.dumps({"base":version, "edits":[{
        "patch":name, "target":"notebook::score", "op":op, "value":value
    }]})
twice = change("growth::twice", "scale", 2)
tip = change("bonus::tip", "add", 3)
for name, changes in [("first", [twice, tip]), ("second", [tip, twice])]:
    with open(name + ".jsonl", "w") as out:
        for entry, args in [("apply_batch", [changes]), ("status", []), ("score", [1])]:
            print(json.dumps({"op":"call", "entry":"notebook::" + entry, "args":args}), file=out)
PY
faux_live --profile interpreter run initial first.jsonl
faux_live --profile jit run initial second.jsonl
```

两次申请都返回旧评分 2，状态均为 `Adopted`。最前面的子句在最外层，第一种顺序得 `2 × (2 + 3) = 10`，第二种得 `2 × 2 + 3 = 7`。组合失败时 `notebook::report` 保存错误，应用不申请采用。若无需再查询已申请的结果，可调用 `notebook::release_ticket`。提交后该编号返回 `Unknown`，等待子任务的申请仍会在原定边界尝试采用。

## 接单期间准备新版本

`prepare` 加上 `"background":true` 后，在当前线程检查变更，另开线程装配和选版。新机器码或优化后的解释指令都在准备线程生成。宿主可用 `ready` 查询编译线程是否结束。`finish` 等它结束，在原线程恢复本地共享的常量和寄存器布局，核对链接并返回计划。发布需要另行调用 `adopt`。再次 `prepare` 会丢弃工具里上一份未采用的计划或后台结果。

若程序在后台准备期间已自行换版，`finish` 仍返回原计划的报告。工具在收到报告时就会释放过期计划对代码的引用。试验提升和预演后的普通提交也会触发这项检查。随后对过期计划执行 `preview`、`trial` 或 `adopt` 均返回 `Stale`。已创建的试验继续独立运行。

```sh
faux_live --profile jit run initial <<'JSON'
{"op":"prepare","background":true,"change":[{"add":"module alt : sim\npatch change on notebook.score { replace(n) { n+5 } }"}]}
{"op":"call","entry":"notebook::score","args":[1]}
{"op":"ready"}
{"op":"finish"}
{"op":"call","entry":"notebook::score","args":[1]}
{"op":"adopt"}
{"op":"call","entry":"notebook::score","args":[1]}
JSON
```

三次得分依次为 2、2、6。即使后台工作已经完成，发布前接纳的请求仍然使用原来的定义。

## 等待旧工作结束再采用

准备好计划后，可以发送 `{"op":"drainAndAdopt","timeoutMs":30000}`。工具在 30 秒的期限内按原版本恢复旧任务，等它们交付后，用最新已提交的数据迁移并尝试采用。等待期间这个命令流不能处理下一行。需要在此期间交回闭包或手动推进时，分次使用 `drain`、`releaseClosure` 和 `adopt`。

期限用尽返回 `Blocked` 和 `blockers`，本段执行故障返回 `Fault` 和位置。已经提交的旧工作保留，故障段的托管写入回滚。只要版本和代次仍匹配，处理阻塞或故障后就能用原计划再试。

## 交回闭包

`call` 的结果若含函数，运行器把每个函数换成 `{"$closure":编号}`，捕获环境保存在该实例内。可以把这个值放回签名相符的参数中。数组、记录和带负载的分支也遵守这条规则。运行 `{"op":"closures"}` 可列出仍保留的编号。

使用结束后发出 `{"op":"releaseClosure","id":编号}`。释放前，`adopt` 和 `checkpoint` 报告 `Blocked`，`snapshot` 中的阻塞链包含返回函数的入口和编号。释放后，再传入或释放这个编号会得到 `Stale`。编号只在当前进程的当前实例内使用，不写入检查点。

迁移函数可以构造新闭包。`preview` 在这些位置显示 `{"$closure":null}`。预演结束就丢弃隔离状态，没有持有回调，也没有可传回的编号。成功采用后用 `snapshot` 读取实际编号。

## 保存状态并恢复

要在另一个进程恢复同一程序的数据，在同一会话导出应用目录并写下检查点。先用 `drain` 让挂起的旧工作继续执行。未排空的工作、活动借用、尚未交付的输出或事件都会让 `checkpoint` 返回 `Blocked`。

Rust 宿主用 `Checkpoint::decode` 读取文件原始字节。`resume` 使用同一入口。记录里的每个字段在检查点中含多层包装，读写两端按编码后的 JSON 检查，最多 1040 层。超限时不会替换原检查点。

```sh
faux_live --profile interpreter run initial <<'JSON'
{"op":"call","entry":"notebook::change_after_wait","args":[9]}
{"op":"drain"}
{"op":"export","dir":"edited"}
{"op":"checkpoint","path":"saved.json"}
JSON
faux_live --profile jit resume edited saved.json <<'JSON'
{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::score","args":[1]}
JSON
```

`resume` 核对程序版本和执行限额。两种配置可互换。恢复后发布代次为 1，原请求的状态为 `Adopted`，评分为 11。旧进程的句柄和采用计划不能带到新实例。

## 重启后编辑刚增加的子句

`export` 复制原生基础镜像及完整可编辑版本。新进程重建所需的增量实现。它从初值和发布代次 0 开始，不恢复上个进程的堆、请求票据、活动任务或 JIT 地址。

```sh
faux_live --profile jit inspect derived extra::bonus > bonus.json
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
faux_live --profile jit run derived edit.jsonl
faux_live republish updated fresh
faux_live --profile interpreter report fresh
faux_live --profile interpreter run fresh <<'JSON'
{"op":"call","entry":"notebook::score","args":[1]}
JSON
cd "$faux_root"
```

第二次运行的两次评分依次得到 `5` 和 `10`。新的通知只改了 `extra::bonus` 内的那个整数。`republish` 在构建机上为修改后的程序重建完整原生镜像。`fresh` 中再次得到 `10`，且报告中 `compiled` 和 `bytecode` 都为空。`archive` 写出的纯定义文件也可交给 `faux-pipeline release` 或 `faux-live import 应用目录 版本.json`。

## 在程序里移植结构化函数体

`transplant` 从当前版本读取一个声明的 `editableBody`，用 `revise_definition` 把它装进另一个声明的词法环境，再调用 `apply`。这里仅给出两个定义的名称。函数体由程序自己从发布物取得，过程中无需拼接或解析源码。

```sh
faux_live --profile interpreter run "$work/initial" <<'JSON'
{"op":"call","entry":"notebook::transplant","args":["notebook::version","notebook::score"]}
{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::transplant","args":["notebook::alternate","notebook::score"]}
{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::score","args":[1]}
JSON
```

第一次试图把返回文本的函数体给整数函数，得到 `2` 和 `"Conflict"`。第二次移植 `alternate` 的函数体，发起工作依旧返回 `2`，随后读到 `"Adopted"`，新评分为 `11`。

## 在程序里改写函数体的一部分

`notebook::edit_text` 接收查询时的版本、定义、该版函数体内的位置和新文本。它核对工作版本，从发布物取得当前的 `editableBody`，用 `quote_text` 编码文本，再用 `replace_property` 替换指定位置。这里只改文档副本。调用 `revise_definition` 时，编译器才在声明原来的词法环境中重新检查整个函数体。通过后，程序分析影响并申请采用。

```sh
cd "$work"
faux_live inspect initial notebook::caption > caption.json
python3 - <<'PY' > body.jsonl
import json
with open("caption.json") as f:
    info = json.load(f)
path = "/block/stmts/0/kind/Expr/kind/Str"
edit = {"op":"call", "entry":"notebook::edit_text",
        "args":[info["version"], info["id"], path, 'a "quoted" title']}
caption = {"op":"call", "entry":"notebook::caption"}
for action in [caption, edit, {"op":"call","entry":"notebook::status"}, caption, edit, {"op":"report"}]:
    print(json.dumps(action))
PY
faux_live --profile interpreter run initial body.jsonl
faux_live --profile jit run initial body.jsonl
cd "$faux_root"
```

两次运行各自从 `before` 开始。发起工作读到 `Pending`，下一次查询读到 `Adopted`，标题为 `a "quoted" title`。再次发送原请求得到 `Stale`。两种配置都只有 `notebook::caption` 需要新实现。

`read_property` 与 `replace_property` 用 JSON Pointer 指定位置。成员名里的 `~` 写成 `~0`，`/` 写成 `~1`。例如，读取成员 `~2` 的路径是 `/~02`，写成 `/~2` 会报错。`replace_property` 的第三个参数可以是任意一个完整的 JSON 值。若位置不存在、值无法解析或合成的文档超过 256 层，返回带 `error` 的对象。这个位置只用来编辑刚查询的文档，不能用它在另一个版本中寻找对应的调用。

## 有限次观察现场字段

```sh
faux_live build "$work/panel" "$faux_root/examples/evolving/panel.fox"
faux_live --profile interpreter run "$work/panel" <<'JSON'
{"op":"observe","field":"panel::State.input","limit":2}
{"op":"call","entry":"panel::edit","args":["abc"]}
{"op":"call","entry":"panel::edit","args":["abc"]}
{"op":"inspect","id":"panel::State.input"}
{"op":"frames","region":"panel::edit"}
{"op":"observe","field":"panel::State.input","limit":0}
JSON
```

`inspect` 的 `writers.observed` 记录版本、代次、执行配置和状态修订区间。第一段在 `resources/panel::panel/input` 观察到空串变成 `abc`，第二段没有净变化。每段记录入口、输入、入口后端和该段提交时的字段变化。排空时只标出 `drain`。故障或取消不占用采样次数。工作中间的写入、同值覆盖、实际执行赋值的内层函数仍属 `unknown`。静态可能写入者另列于 `possible`。这项观察会额外读取实例快照，默认关闭。

每个实例可以观察一个字段的 1 至 256 次提交，每次最多取 1024 个位置，超出时报告 `truncated`。开启新观察、设置次数为 0、成功采用新版本或从检查点重启都会清除原记录。程序可用 `std.program.observe_field(id, limit)` 申请同样的观察，成功提交后生效，用 `inspect_definition` 读取。布局依赖见 `implementations`。

现场查询还返回 `selectedImplementations`。在上例中，`entries` 里能查到 `panel::edit` 的入口、绑定和后端。每条 `frames` 记录把本体的布局前提对应到当前入口实际展开的帧号。独立调用另列在被调者的入口。若装载器还需核对包含该字段的记录或和类型的整体形状，`hostedShape` 为真。这里报告选版依据，实际写入另查 `writers`。缺少展开记录或无法分析的范围列在 `unknown`。离线查询没有实例的执行计划。

`frames` 和程序内的 `inspect_frames` 查询当前工作所用实现的展开帧。`flavor` 为 `selected`，同时返回版本、执行身份和后端。每帧的 `caller.frame` 指向调用者，`caller.source` 包含调用位置、来源和作用于该位置的子句。相同函数在不同位置展开时各有自己的帧。守卫已经改走独立入口的调用需另外查询该入口。旧发布物没有保留展开树时返回 `missingFrameTable`。

`siteScope` 为 `semanticRegion`，表示帧内列出对应语义区域的位点。可据此追溯来源，实际执行次数需单独测量。离线的 `release frames` 和 LSP `faux.frames` 只展示全速中端内联形，标为 `full`。

## 试算、拒绝和迁移

- `prepare` 可接收上述带版本的变更，或直接接收相对于当前程序的编辑数组。它替换会话内待采用的计划，返回影响、执行方案和当前阻塞者。`preview` 在隔离视图中执行迁移。预演后若有普通工作提交，原计划将返回 `Stale`，必须重新准备。
- 可在 `prepare` 操作中添加 `"migration":[{"convert":["old::total","new::total","new::convert"]}]`，使用候选版本的纯函数显式转换状态。其他操作为 `{"relocate":["旧根","新根"]}`、`{"discard":"旧根"}`、`{"discardField":["记录","字段"]}`、`{"initialize":"新根"}`。
- 字段改名时用 `{"relocateField":["storage::Point","qty","amount"]}`。旧版只有 `qty`，新版只有同类型的 `amount`。每个点的值及原有句柄一起迁移，表中名为 `qty` 的键保持不变。若同时用 `relocate` 迁走了组件类型，仍在 `relocateField` 中填写旧类型。见[程序自己申请改名、事件及组件迁移测试](../../native/tests/field_migration.rs)。
- `initialize` 指定新根的初值。例如 `[{"relocate":["totals::current","archived::prior"]},{"initialize":"totals::current"}]` 把累计值及原句柄移到归档根，在原名下重新计数。反向迁回时，须先在同一计划里说明如何处置当前累计值。例如 `[{"discard":"totals::current"},{"relocate":["archived::prior","totals::current"]}]` 只保留归档根的身份，当前累计值的句柄失效。组件移入已占用的名称时也须显式处理旧安装。
- 转换函数的参数可用另一个类型名重述旧布局。表键的记录字段和枚举分支必须按旧声明顺序排列，嵌套的键也一样。这样遍历旧表时仍按原来的键序读取。即使当前表为空，换了顺序的参数也会阻塞迁移。
- `discardField` 只解绑被删字段中的值。其他位置或宿主仍持有的闭包继续阻塞采用。组件改名时须用旧布局名声明删除，目标中仍保留的字段不能同时声明丢弃。转换函数读取完整旧值，其输入不能含有旧闭包。
- 同一个类型既能用于组件，也能作为普通记录存进根。单独查询 `stored_blockers` 时还没有候选布局，会保守列出可能保留的闭包。`prepare` 会核对每处存储的目标布局。若只有组件和归档根移到新类型并丢弃回调，原记录中的回调仍要先解绑。
- 组件类型同样可以作为迁移目标。每个对象保持自己的出生号。`relocate` 逐项保留安装身份和已有字段的句柄，新增字段取纯默认值。`convert` 为每次安装调用一次纯转换函数并重新安装，旧句柄失效。`discard` 随类型卸载丢弃所有旧安装。没有指示时，仍有数据的组件类型不能卸载。见[逐组件换算的命令和失败回滚测试](sensors.md)。
- `{"op":"roots"}` 按当前版本和代次列出持久根、实体已安装的组件及其布局名。枚举不复制值或产生闭包号。`{"op":"snapshot"}` 复制对应的根和实体值，同时显示阻塞者。每次取快照都须释放其中交付的闭包号。
- `call` 也可以进入任务。收到 `Suspended` 后，用 `{"op":"drain"}` 推进一次，再查询状态。`Blocked` 不会自动重试，在阻塞者退出后可以再次 `adopt`。
- 失败行带有 `status` 和 `error`。换版阻塞时，`blockers` 逐条列出原因。程序可以用 `read_property(outcome(), "/blockers/0")` 从票据读到第一条。票据记录结算时的版本和代次。普通工作故障另有 `fault`，含类别、节点和节点内序号、段与帧。进程继续处理下一行，便于检查原版本和状态。任意一行失败都会使本次 `run` 最终以非零状态退出。

## 程序内申请单位变更

[units.fox](units.fox) 通过 `request_migration(change, migration)` 同时申请行为和状态变更。第二个参数是上面迁移数组的 JSON 文本。程序拿到票据后又按旧单位记了一笔，候选版本的纯函数必须把这笔也换算进去。

```sh
faux_live build "$work/meter" "$faux_root/examples/evolving/units.fox"
python3 - <<'PY' > "$work/meter.jsonl"
import json
code = """module units : sim
fn scale(n:i32)->i32 { n*100 }
patch in_cents on meter.record { around(delta) { next(scale(delta)) } }
"""
edits = json.dumps([{"add":code}])
steps = json.dumps([{"convert":["meter::total","meter::total","units::scale"]}])
print(json.dumps({"op":"call","entry":"meter::revise","args":[edits,steps,7]}))
print(json.dumps({"op":"call","entry":"meter::status"}))
print(json.dumps({"op":"call","entry":"meter::record","args":[2]}))
print(json.dumps({"op":"snapshot"}))
PY
faux_live --profile interpreter run "$work/meter" "$work/meter.jsonl"
```

首次返回 7，随后可读到状态 `Adopted`。旧累计值换算成 700，第二笔再增加 200，快照中的 `meter::total` 为 900。变换出错会保留已提交的业务写入和旧程序，票据报告失败。

端到端回归命令为 `cargo test --locked --offline --manifest-path native/Cargo.toml --test live_cli --test self_edit --test live_delivery --test live_data`。

## 按一次工作采样

在前面构建的 `initial` 上运行。第一条请求结束后程序采用新版，第二次调用查询新版，第三次调用溢出。三次都返回采样记录，最后一条故障使运行命令以非零状态退出。

```sh
faux_live --profile interpreter run initial <<'JSON'
{"op":"call","entry":"notebook::revise","args":[3],"sample":true}
{"op":"call","entry":"notebook::score","args":[1],"sample":true}
{"op":"call","entry":"notebook::score","args":[2147483647],"sample":true}
JSON
```

给 `call` 或 `drain` 增加 `"sample":true`。返回的 `sample` 记录工作开始时的版本、代次、执行身份、策略和输入。`intervalNs` 为相对本次命令流开始的单调时钟起止值，包含工作结算，故自更新的准备和采用也会计入。第一条的采样版本与 `start.version` 相同，可能与结算后的 `version` 不同。

使用 `--features faux-vm/count` 构建时，`sample.counts` 给出解释操作、JIT 进入与恢复、四个方向的跨界总数。发生跨界时 `bridges` 逐项给出调用者、目标、方向和次数。`site` 标识调用位置，`inlined_at` 从内到外列出内联调用点。`words` 表示一次调用的输入与返回窗口字数，逻辑值路径不估算字数。旧制品可能缺少位置。未编入计数器时 `counts` 为 `null`。普通工作只执行一次，不会为测量分配而重放。
