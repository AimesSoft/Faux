# 编辑随应用发布的 Faux 工程

[服务](service.fox) 收到 `"two"` 时调用 [rule.fox](rule.fox) 中的 `weight(1)`。[correction.fox](correction.fox) 只给这次调用加 3。下面先在文件里把系数 2 改为 4，再让 [source_project.fox](source_project.fox) 用 `std.program` 把同一处改为 6。

从仓库根目录开始，在同一个 Bash 会话中运行。示例使用 Rust、LLVM 和 Python 3，两个工具都关闭了可选的展示库。运行前需要本机已有依赖。示例工作目录由 `mktemp` 新建。

## 发布初版并签出草稿

```sh
repo=$(pwd)
work=$(mktemp -d)
faux_release() {
    cargo run --quiet --locked --offline --no-default-features \
        --manifest-path "$repo/pipeline/Cargo.toml" --bin faux-pipeline -- release "$@"
}
faux_project() {
    faux_release project "$@"
}
faux_live() {
    cargo run --quiet --locked --offline --no-default-features \
        --manifest-path "$repo/native/Cargo.toml" --bin faux-live -- --cache "$work/cache" "$@"
}
cd "$work"
mkdir source
cp "$repo"/examples/evolving/{service,source_project,rule,correction}.fox source/
faux_project build store source service.fox source_project.fox --mods rule.fox correction.fox
faux_project export store first.json
faux_live import app first.json
mv source original-away
mv cache cache-away
faux_project checkout store mine > first-info.json
faux_project inspect store > metadata.json
```

`build` 接受相对于源码目录的路径。也可在目录中放 `.faux-project.json`，只传仓库和目录。清单的 `files` 数组按编译顺序列出本体和扩展，例如 `{"files":[{"path":"service.fox"},{"path":"rule.fox","is_mod":true}]}`。编译时补齐的标准库源码也随工程签出。

仓库的 `current.json` 指向一份不可变归档。签出目录含完整文件、清单和基础归档 `.faux-base.json`。增删或移动文件时同步修改清单的 `files`，保留 `base`。只有整批保存完后才提交。

## 用普通编辑器修改文件

这里用 Python 模拟编辑器保存，直接替换一个字节。

```sh
python3 - <<'PY'
from pathlib import Path
rule = Path("mine/rule.fox")
rule.write_bytes(rule.read_bytes().replace(b"value * 2", b"value * 4"))
PY
faux_project preview store mine
faux_project publish store mine
faux_project export store second.json
```

`preview` 的 `files` 列出原文和新文本，`impact` 列出受影响的定义。发布成功后，仓库已是第二版，应用仍在初版。原草稿留在签出时的基础上。

## 换版后由程序继续编辑

将签出时的程序版本 `version` 和工程修订 `projectRevision` 交给 `prepareArchive`。新建实例的代次 `generation` 为 0。三个值分别核对。即使只插入注释而程序版本不变，工程修订也会变化。

```sh
python3 - <<'PY' > actions.jsonl
import json
base = json.load(open("first-info.json"))
call = {"op":"call","entry":"service::receive","args":["two"]}
prepare = {"op":"prepareArchive","path":"second.json","generation":0,
           "version":base["version"],"projectRevision":base["projectRevision"]}
for action in [
    call, prepare, {"op":"preview"}, {"op":"adopt"}, call,
    {"op":"call","entry":"source_project::edit","args":["rule::weight","6"]},
    {"op":"call","entry":"source_project::status"}, call,
    {"op":"archive","path":"third.json"},
    {"op":"export","dir":"edited"},
    {"op":"checkpoint","path":"state.json"}
]:
    print(json.dumps(action))
PY
faux_live --profile interpreter run app actions.jsonl > replies.jsonl
python3 - <<'PY'
import json
rows = [json.loads(line) for line in open("replies.jsonl")]
assert [rows[i]["result"] for i in (0,4,5,6,7)] == [5,12,"Pending","Adopted",21]
assert [rows[i]["generation"] for i in (0,4,7)] == [0,1,2]
PY
faux_live project edited extracted > third-info.json
grep 'value \* 6' extracted/rule.fox
faux_live --profile jit resume edited state.json <<'JSON'
{"op":"call","entry":"service::receive","args":["two"]}
JSON
```

当前工作提交后才采用程序自己的请求。三个工作在同一实例上依次得到 5、12、21。带上检查点恢复，下一次得到 30。支持 JIT 的机器可交替使用两种配置。提取工程时只需要发布目录及其归档。会话中的 `{"op":"project"}` 与 `{"op":"checkout","dir":"新目录"}` 则读取实例实际采用的版本。

`prepareArchive` 也接受[迁移规则](self_edit.md#试算拒绝和迁移)和 `"background":true`。后台准备时先 `finish` 领取计划。准备和预演都不会发布到实例。若采用失败，可继续在旧版本处理工作，并归档该实例正在使用的工程。

结构化预检 `checkEdits` 在附带工程时同时接收 `version` 和 `projectRevision`。应把返回的完整 `change` 交给 `prepare`，这样即使同一程序已有新工程修订，旧变更也会被识别出来。

已有工程的实例要求 `prepareArchive` 指向当前工程的直接后继或当前版本。如果实例仅含结构化定义，也可以用它附上含工程的完整归档。此时传入当前 `version` 和 `generation`，省略 `projectRevision`。

## 实例错过中间版本或需要回退

宿主用 `prepareRelease` 显式选择已发布的完整归档。除当前版本、修订和代次，还需给出目标的 `targetVersion` 和 `targetProjectRevision`。只有目标归档不含工程时才省略后一个字段。任一身份不符都返回 `Stale`，归档无法解码返回 `Conflict`。迁移、后台准备、预演和采用沿用同一流程。

下面重新启动初版，直接选择第三版，然后回到初版。回退沿用当前累计值，三次接收分别得到 5、14、19。恢复某一时刻的数据要另用匹配的检查点。

```sh
python3 - <<'PY' > select.jsonl
import json
first = json.load(open("first-info.json"))
third = json.load(open("third-info.json"))
def choose(current, generation, path, target):
    return {"op":"prepareRelease", "path":path, "generation":generation,
            "version":current["version"], "projectRevision":current["projectRevision"],
            "targetVersion":target["version"], "targetProjectRevision":target["projectRevision"]}
call = {"op":"call","entry":"service::receive","args":["two"]}
for action in [call, choose(first, 0, "third.json", third), {"op":"adopt"},
               call, choose(third, 1, "first.json", first), {"op":"adopt"}, call]:
    print(json.dumps(action))
PY
faux_live --profile interpreter run app select.jsonl > selected.jsonl
python3 - <<'PY'
import json
rows = [json.loads(line) for line in open("selected.jsonl")]
assert [rows[i]["result"] for i in (0,3,6)] == [5,14,19]
assert [rows[i]["generation"] for i in (0,3,6)] == [0,1,2]
PY
```

## 从第三版继续开发

```sh
faux_project import store third.json --base second.json
faux_project export store third.source.json --source
faux_project import rebuilt third.source.json --source
faux_project checkout rebuilt another
python3 - <<'PY'
from pathlib import Path
rule = Path("another/rule.fox")
rule.write_bytes(rule.read_bytes().replace(b"value * 6", b"value * 8"))
PY
faux_project publish rebuilt another
faux_project export rebuilt fourth.json
for archive in first.json second.json third.json fourth.json
do
    faux_release reference "$archive" service::receive '["two"]'
done
faux_live import fresh fourth.json
faux_live run fresh <<'JSON'
{"op":"call","entry":"service::receive","args":["two"]}
JSON
cd "$repo"
```

四份归档分别从初值调用，依次得到 5、7、9、11。重新全量构建的 `fresh` 也得到 11。`--source` 只保存源码、依赖和对应记录，导入者需要文本前端以重建定义。普通 `export` 则同时保留可装载的结构化定义。

## 并发、重绑和结构化归档

- `import 新仓库 完整归档` 创建独立仓库。更新已有仓库要提供 `--base 基础归档`，候选须由该基础派生。需要脱离工程继续编辑时，用 `export 仓库 新归档 --structured` 明确另存，再用 `release edit` 等命令操作。
- `faux-pipeline release lsp 完整归档` 的 `faux.program` 无参数请求返回版本和工程修订。带上这两个字段可用 `faux.project` 查询文件与来源对应，或用 `faux.preview` 取得结构化编辑的 `projectDiff`。修订过期返回 `-32801`。
- `publish` 不会覆盖已签出的文件。旧草稿直接提交返回 `Stale`，可用 `merge 仓库 旧草稿 新草稿` 三方比较。合并后会重新检查，仍需显式发布新草稿。冲突报告中的 `files` 和 `publishedFiles` 分别显示草稿和当前发布物相对共同基础的差异。
- `build`、`publish` 和 `import` 会在取得仓库写锁后复核本次输入，包括另行传入的移动表、附加编辑或导入归档。等锁时又保存了文件，原命令可能返回 `Stale`。确认整批保存完成后再预览、提交。写锁只协调仓库发布，编辑器仍可继续保存草稿。
- 使用通配导入的函数可能在其他文件修改后解析到另一模块。若旧代码仍写着 `rate()`，实际提供者却要从 `a` 换成 `b`，提交会报告绑定冲突。可以在同一批中将调用改为 `b.rate()`。见[跨模块调用测试](../../pipeline/tests/project_delta.rs)。
- 新增补丁也可能改变先后顺序。若 `order after tip` 原来指向 `b.tip`，在更靠前引入的模块中追加同名补丁会触发冲突。要保留原目标，可明确写成 `order after b.tip`。
- 新写的 `@行:列` 或节点号按草稿中的目标声明定位。可以用同一批 `--edits` 修订其他函数，检查以整批结果为准。合并时若另一侧的修改使新写的行列或序号落到别处，会报告原来选中的原文和位置，需要重新确认。另一侧在旁边写了文字相同的调用，分不清哪一处是原来的，也按这种情况报告。若要选中结构化修订才会新增的调用，可在草稿中直接写出该调用，或使用能在最终候选上唯一命中的调用选择器。见[混合编辑测试](../../pipeline/tests/project_selectors.rs)。
- 合并时用签出草稿的修订作为共同基础。新工程记录最近 64 个上游修订号。旧归档可能只记录直接父版。两个分支的文件内容不同时，无法确认共同基础就会拒绝合并。若你已在独立仓库发布了自己的修改，应从双方分叉前的版本签出草稿，把自己的文件放入草稿，再与上游合并。不要把自己分支的最新版本当作共同基础。
- `preview`、`merge` 和 `publish` 可附加 `--moves 移动.json`，内容如 `{"rule.fox":"pricing.fox"}`。用 `--edits 编辑.json` 将结构化编辑和文件变更一同检查。合并过期草稿时，要先核对附加编辑在当前版本上的含义，传入 `{"base":"当前程序版本","projectRevision":"当前工程修订","edits":[…]}`。两个选项都只用于本次命令。合并输出的是文件草稿，下一次发布仍须传入相同选项。
- 在 `--edits` 中写 `[{"remove":"rule"}]`，同时让草稿清单保留 `rule.fox`，表示显式撤下再重交。即使名称和内容不变，新声明也有新来源。仍引用它的 `correction::premium` 须在同一批中用 `retarget` 确认目标。核对预检报告中候选的 `projectSource`，把选定候选的 `operation` 追加到该编辑数组。原地修改函数体或用编辑器的临时文件替换原文件都会保留声明来源。
- 在已有文件中新写普通的 `fn` 或 `task` 也保留原有声明的来源，活动实例的状态和其他文件选中的调用位置都不需要重绑。新函数可以写在任意两条顶层声明之间，也可以和旧函数体的修改一起提交。它有自己的来源，以后能继续修订或成为补丁的目标。若新名字会让旧代码改用另一个提供者，提交仍会报告绑定冲突。合并时一方加函数、另一方改旧函数体，两者都会保留。双方在同一处插入不同内容，或各自加了同名函数，需要作者确认。见[新增函数测试](../../pipeline/tests/project_functions.rs)。
- 新写 `struct`、`unique struct` 和 `enum` 也按上一条处理，可以插在任意两条顶层声明之间，并在同一份草稿里给它写方法、让旧函数体使用它。若新名字会让旧代码的参数、字段或扩展改指它，提交会报告绑定冲突，可以在旧代码中写出模块名。给新类型写 `impl`、改变体、改名或删除类型仍会重新引入整个模块。删掉后再写回一模一样的类型也是新类型，不能接手旧类型存下的值。见[新增类型测试](../../pipeline/tests/project_types.rs)。
- 给已有类型新写普通方法也按上一条处理，例如 `fn Connection.size(self: Connection) -> i32 { … }`、没有 `self` 的 `fn Connection.empty()`，以及 `task` 方法。类型可以属于同一文件、别的模块或语言内建，写作 `fn service.Connection.size(…)` 或 `fn i32.scaled(…)`。整个程序中同一类型的方法不能重名，重复时报告后一处的行列。方法始终属于写下它的模块，它所属的类型撤下重交，或通配导入改由另一个模块提供同名类型时，都要重新确认。
- `x.f()` 先找 `x` 的类型上的方法，再找接口实现，最后找保存函数的字段。新增的 `f` 若会接管旧代码中原来由后两者处理的调用，提交会报告绑定冲突，并给出这处调用所在的声明和行列。可以给新方法换个名字。确实要改用新方法时，在同一份草稿里改写那个函数的体。新写的体按草稿中的名字解析。合并时也会检查草稿新写的调用是否会被上游的方法接管。
- 新方法可以与已有字段同名。字段的来源、状态和已有补丁都不变，只有编辑地址从 `shapes::Row.n` 变成 `shapes::Row.#member.n`，原地址改指方法。方法写在别的模块时，字段地址不变。若已有补丁在源码中写的是 `on shapes.Row.n`，这种写法现在指方法，提交会报告冲突。错误报告的 `error.selectors` 列出 `retarget` 操作，把它加入 `--edits` 即可继续选中原来的字段，补丁目标会写回为 `shapes.Row.#member.n`。见[新增方法测试](../../pipeline/tests/project_methods.rs)和[两种交付后端的活动实例](../../native/tests/project_methods.rs)。
- 已有 `struct` 和 `extend` 的字段可以单独增删或调换次序，后来新增的类型也一样。类型、其余字段和同文件的其他声明保留来源。
  - **新增字段**：带默认值时直接采用，已有的值（包括嵌在组件、容器和枚举负载里的）补上默认值，以后修改默认值不影响它们。没有默认值的新字段只要遇到已有的值就会阻塞。
  - **撤下字段**：采用时要用 `discardField` 确认丢弃，或用 `relocateField` 指明改成了哪个字段。
  - **改名**：在撤下 `qty` 的同一份草稿里写 `amount was qty: i32`，类型不变时，采用会自动沿用 `qty` 的旧值。采用以后可以删去 `was qty`，字段的身份和旧值都不受影响。没有写明的改名只列出可选的新字段，不会替你认定。
  - 含有这个类型的表键随字段次序变化，对应的状态根要重建。
  - 见[字段测试](../../pipeline/tests/project_fields.rs)和[两种交付后端的活动实例](../../native/tests/project_fields.rs)。
- 双方各自给同一类型加不同字段可以合并。以下情况需要作者确认：各自加了同名字段；一方撤下的字段另一方仍在修改或引用；同一个旧字段一方改名、另一方撤下或改成别的名字；一方调换次序，另一方改动其中一行，按位置合并后得到双方都没有写过的字段；双方改了同一个默认值，合不出唯一结果。
- 字段换类型，把字段移到同一类型的另一条 `extend`，把保留的字段改称由别的字段改名而来，或修改 `extern struct`，仍按整个模块重新引入处理。采用时的阻塞说明会列出是哪些字段变了。
- 普通 `fn`、`task`、类型上的方法、实现中的方法、接口方法和登记的回调可以直接改签名。同一模块的状态、其他函数和补丁都不受影响，后来新增的函数也一样。只在末尾新增有默认值的形参、给原有形参补默认值，或公开原来私有的函数时，旧调用不用改，函数的来源也不变。例如把 `weight(value: i32)` 改成 `weight(value: i32, by: i32 = 2)`。
- 签名的其他变化只让这一个函数重新引入，包括新增必填形参，删去、改名、换序或改类型，以及改结果、泛型、约束和 `pure` 等承诺。改接口方法时，接口和写出新签名的实现方法重新引入，其他实现和使用者的来源不变。
  - **旧调用**：没有改写的调用逐处与新签名比较。实参对应的形参、类型、需要求值的默认值次序或结果有变化时，提交会列出这些调用的行列。类型检查通过的调用也要比较，交换两个 `i32` 形参就不会报类型错误。同一个函数体里只改写了一处时，其余没有改的仍会列出。
  - **改写或确认**：可以改写调用，例如写明实参名 `price(count: 2, item: x)`。确实要按新签名解释时，把错误报告 `error.signatures.operations` 中的 `confirm` 操作加入 `--edits`，例如 `[{"confirm":"shop::price","callers":["shop::sell"]}]`。
  - **补丁**：以这个函数为目标的补丁用 `retarget` 确认，候选列在 `error.selectors` 中 `kind` 为 `signature` 的项里。同一处调用也要 `confirm` 时，两项一起提交。
- 加形参后，包住这个函数或其调用的 `around`、`replace` 必须在同一批中写出全部形参，例如 `around(value, by) { next(value, by) + 3 }`。只改通知的形参名和个数时，补丁仍是原来的那一条。新形参若与函数体引用的状态、函数或模块同名，提交会报告它遮住了哪一处引用，换个形参名即可。
- 合并时，兼容的签名修改可以与对方的修改放在一起，对方新写的调用使用默认值。一方重新引入了函数或接口，另一方又改过它，或新写了对它的调用、实现、约束时，需要作者确认。双方各自改了同一个签名时也要确认。见[签名测试](../../pipeline/tests/project_signatures.rs)和[两种交付后端的活动实例](../../native/tests/project_signatures.rs)。
- 一方调换实参、构造字段或匹配分支的次序，另一方改写其中一项时，若合并会把改动接到另一项上，`merge` 会报告冲突并指出位置。见[合并测试](../../pipeline/tests/merge_labels.rs)。
- 普通的 `fn`、`task` 和方法没有别处使用时可以直接从文件中删去，其余声明、状态和补丁都不变。仍有函数、默认值、登记或补丁使用它时，提交会列出使用方，须在同一批中改写或删除。改写后的函数若仍留着 `rate()` 这样的写法，而它会改指另一个同名声明，也会报错，写成 `b.rate()` 即可。以后再写同名函数得到新的来源，合并和旧的登记入口都不会把它当作原来那个。有任务正在运行时，要等它结束才能换到删去它的版本。结构化编辑写作 `[{"remove":"rule::weight"}]`。见[删除测试](../../pipeline/tests/project_removal.rs)。
- 函数和方法改名时，在新声明前写明旧名，例如 `was weight fn grade(value: i32) -> i32 { … }`，并在同一份草稿里改掉全部引用。声明的来源、选中这些调用的补丁和其中匿名函数的来源都不变。提交后 `was weight` 可以留着，也可以删去。结构化编辑 `[{"rename":"rule::weight","to":"rule::grade"}]` 按绑定自动改写全部引用。同一份草稿里还可以改它的函数体和签名。只有写明才算改名，没有写 `was` 时按删除和新增处理。旧声明不存在、旧名仍在使用，或新名字会指向局部变量时都会报错。改过名的函数还在时，它用过的名字不能给另一个声明用。按旧名登记的入口不会跟着换，要重新登记。见[改名测试](../../pipeline/tests/project_rename.rs)。
- 以下改动仍按整个模块重新引入处理：删除或改名类型，改变枚举的变体，增删接口方法或改关联类型，改 `impl` 的泛型和约束，调换原有声明的次序、增减 `use`，以及在文件里新写其他声明（状态、常量、登记、补丁、接口及其实现）、`extern fn` 和 `extern struct`。有活动状态时需要显式迁移，选中其中调用的补丁需要 `retarget`。
- 把原有的 `weight(1)` 调用拆成两处时，查看错误报告的 `error.selectors`。若新源码显式标记 `#two` 和 `#four`，作者可通过 `[{"retarget":"correction::premium","target":"rule::double","key":"four"}]` 选择后者。检查通过后再发布，详见[命令行回归](../../pipeline/tests/project_cli.rs)。
