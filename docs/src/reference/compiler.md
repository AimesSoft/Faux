# 编译器 `fauxc`

`fauxc` 可以检查源文件、导出模块制品、比较版本，或用参考解释器运行程序。

## 命令用法

```text
fauxc <源文件>… [--mod 文件]
fauxc emit <源文件>… [--mod 文件] [--base 版本] [--prior 旧制品目录] -o 目录
fauxc api 制品.json --base 版本 [--prior 上一版.json] [--anchors 手工映射.json]
fauxc compat 旧版本.json 新版本.json [扩展.json…]
fauxc run [选项] <源文件>…
fauxc --version
fauxc --help
```

检查、导出和运行时，将程序及其依赖的源码一并传入。用 `--mod` 标记扩展文件，每个文件写一次。`fauxc` 按 `use` 声明自动加载标准库模块及其依赖。显式传入同名的标准库模块时，以传入的文件为准。

`compat` 依赖与 `fauxc` 位于同一目录的 `faux-pipeline`。在仓库根目录执行以下命令，将两个工具编译到 `compiler/target/release/`。

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc
cargo build --locked --release --manifest-path pipeline/Cargo.toml --bin faux-pipeline --target-dir compiler/target
```

下文假定该目录已加入 `PATH`。

## 检查与运行

将以下两个模块分别保存为 `report.fox` 和 `wide.fox`。

```fx
// report.fox
module report : sim

fn width() -> i32 { 80 }
fn main() -> i32 { width() }
```

```fx
// wide.fox
module wide : sim

patch wider on report.width {
    replace() { 120 }
}
```

检查程序及扩展。

```sh
fauxc report.fox --mod wide.fox
```

检查通过后，`fauxc` 输出声明、表达式和指令统计，以及每条补丁的绑定位置。上例的补丁 `wide.wider` 绑定到 `report.width` 的函数入口。

分别运行原程序和加载扩展后的程序。

```sh
fauxc run report.fox --call report.main
fauxc run report.fox --mod wide.fox --call report.main
```

第一次调用 `report.main` 返回 `80`，第二次返回 `120`。两条命令都在入口返回后结束。

### 运行选项

| 选项 | 含义 |
| --- | --- |
| `--mod <文件>` | 加载一个扩展。没有显式顺序约束时，先列出的扩展在外层。参见[顺序与冲突](../mods/ordering-and-conflicts.md)。 |
| `--call <函数>` | 用全限定名指定入口函数，例如 `report.main`。在开始推进帧之前调用一次。 |
| `--args <JSON>` | 按形参顺序提供同步函数的完整实参数组，需与 `--call` 同用，例如 `--args '["one"]'`。 |
| `--frames <帧数>` | 程序有注册系统、排队的动作或任务、或指定输入时默认推进 `60` 帧。其他程序直接返回。指定 `0` 可跳过调度。 |
| `--input <帧>:<类型>:<JSON>` | 在指定帧之前送入一条输入，可重复。帧号从 `0` 开始，类型可以写成 `Command` 或 `app.Command`。 |
| `--save-dir <目录>` | 指定持久化目录。宿主将已提交的保存请求写入该目录中的 `.fauxsave.json` 文件。 |
| `--load-save <槽名或路径>` | 从文件恢复会话状态。设置了 `--save-dir` 时也可以指定槽名。与 `--call` 同用时，先调用入口，再恢复状态。 |
| `--dump` | 在输出的最后一行打印 JSON 状态快照。 |

`fauxc run` 先打印检查摘要，随后按提交顺序打印 `print` 的输出。指定了 `--call` 时还会输出入口返回值的 JSON 表示。使用调度器时，工具还会输出最终帧号。宿主日志和表现域错误列在末尾。

## 导出与版本检查

`emit` 为每个模块写出一份 `<模块名>.json` 核心形制品。必须通过 `-o` 指定输出目录。

```sh
fauxc emit report.fox --mod wide.fox --base 1 -o out/v1
```

发布下一版时用 `--prior` 指向上一版的制品目录。`api` 可为单个制品生成版本记录，并将结果输出为 JSON。可选的 `--anchors` 指定手工提供的锚点映射。

```sh
fauxc emit report.fox --base 2 --prior out/v1 -o out/v2
fauxc compat out/v1/report.json out/v2/report.json out/v1/wide.json
```

`compat` 检查旧扩展能否用于新版程序。命令成功只表示生成了报告，兼容性取决于报告中的检查结果。参见[版本兼容性](../evolution.md)。

`fauxc run` 在会话开始前固定模块与扩展集合，`fauxc compat` 仅做制品静态检查、不执行程序。需要在运行中持续采用新版本、迁移状态、执行程序自修改或重新发布原生应用目录时，使用 [`faux-live`](faux-live.md)。

## 输入格式

`--input` 的第三段按目标类型解析 JSON。例如 `--input '0:Command:{"Add":[10]}'` 对应第 0 帧输入的 `Command.Add(10)`。

| Faux 类型 | JSON 表示 | 示例 |
| --- | --- | --- |
| 整数、`Wrap<T>`、`Sat<T>`、`fix`、`f32`、`f64` | 数字 | `10`、`0.5` |
| `bool`、`Text` | 布尔或字符串 | `true`、`"draft"` |
| `Id<R>` | 注册表条目名 | `"csv"` |
| `T?` | `null` 或内部值 | `null`、`"draft"` |
| 数组 `[T]`、`[T; N]`、元组 `(A, B)` | JSON 数组 | `[1, 2]`、`["draft", 2]` |
| 结构体 | 含全部字段的对象 | `{"x":10,"y":12}` |
| 无字段外部结构，如 `SaveSlot` | 字符串 | `"slot1"` |
| 无负载枚举变体 | 变体名或以变体名为键、空数组为值的对象 | `"Idle"`、`{"Idle":[]}` |
| 带负载枚举变体 | 以变体名为键、负载数组为值的对象 | `{"Add":[10]}` |

## 状态快照

`--dump` 输出的 JSON 对象中，常用字段如下。

| 字段 | 含义 |
| --- | --- |
| `frame` | 当前已提交帧号 |
| `fault` | 故障记录，无故障时为 `null` |
| `resources` | 模块级 `var` 的当前值，按变量名索引 |
| `registries` | 冻结后的注册表，按注册表名与条目名索引 |
| `output` | 已提交的 `print` 输出行 |
| `log` | 宿主处理外部请求时产生的日志 |
| `tasks` | 等待继续执行的任务数量 |
| `mods` | 本次运行的扩展模块名列表 |

故障记录包含类别与消息（`kind`、`message`）、执行位置（`frame`、`segment`、`semanticSite`）及源码位置（`module`、`file`、`line`、`col`、`function`、`isMod`）。

## 错误与退出状态

读取源码、编译、装载、恢复状态或执行 `--call` 失败时，`fauxc` 向标准错误输出诊断，并以非零退出码结束。编译诊断通常包含文件路径、行号和列号。

检查补丁时，编译器会核对选择器命中数、可见的局部变量、参数传递方式、结果类型、控制流出口和补丁顺序。相关规则见[补丁基础](../mods/patches.md)和[选择器与宿主变量](../mods/selectors.md)。

帧执行期间发生模拟域故障时，参考执行器撤销当前帧的写入，停止推进并打印故障记录。此时进程仍以正常退出码结束。脚本可用 `--dump` 并检查 `fault` 判断运行是否成功。
