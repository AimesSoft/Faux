# 编译器 `fauxc`

本页介绍命令行工具 `fauxc` 的检查模式、核心形导出模式（`emit`）与运行模式（`run`），以及各选项含义、输出格式、输入与状态导出 JSON 格式和错误报告方式。

## 命令用法

`fauxc` 提供检查、导出核心形分发制品（`emit`）、本体版本接口对齐（`api`）、模组兼容检查（`compat`）以及检查并用参考解释器运行（`run`）等模式：

```text
fauxc <源文件>…                                          检查
fauxc emit <源文件>… [--mod 文件] [--base 版本] [--prior 旧本体目录] -o 目录  写出核心形
fauxc api 制品.json --base 版本 [--prior 上一版.json] [--anchors 手工映射.json]
fauxc compat 旧本体.json 新本体.json [模组.json…]
fauxc run [选项] <源文件>…                               检查并运行
    --mod <文件>                   这个文件属于模组（可以写多次）
    --call <函数>                  开局先调用这个函数，如 game.setup
    --frames <帧数>                推进多少帧（默认 60）
    --input <帧>:<类型>:<JSON>     在某一帧送入一条输入（可以写多次）
    --save-dir <目录>              磁盘存档沙盒目录
    --load-save <槽名或文件路径>   开局从槽名或存档文件恢复状态
    --dump                         结束时以 JSON 打印整个状态
fauxc --version                                          查看版本
```

`compat` 需要在 `fauxc` 同目录下找到 `faux-pipeline`。从仓库根目录构建两个工具后，可以用 `examples/checkout/check.py` 复现[扩展兼容性检查](../evolution.md)。

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc
cargo build --locked --release --manifest-path pipeline/Cargo.toml --bin faux-pipeline --target-dir compiler/target
python3 examples/checkout/check.py
```

因为名字解析、类型检查和补丁绑定需要同时看到被引用的模块，调用时应把本体和参与运行或检查的模组源文件一并传入。标准库模块会按 `use` 自动补上，不用写；写了也可以，以写出来的文件为准。不传参数时，`fauxc` 会向标准错误输出用法提示并返回非零退出码。

## 示例程序

本页下面的命令行输出都来自以下极小的示例程序 `game.fx` 和独立模组 `double_score.fx`：

```fx
// game.fx
module game : sim
use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

struct ScoreState { points: i32 }
var score: ScoreState = default
enum Command { Add(i32), Save(SaveSlot) }

phase input
phase logic after input

fn add_points(n: i32) -> i32 {
    let gain = #gain (n + 1)
    gain
}

fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, snapshot())
}

fn request_save(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        write_save(move ticket, slot)
    }
}

system run_commands in input {
    for cmd in inputs::<Command>() {
        match cmd {
            Command.Add(n) => { score.points += add_points(n) }
            Command.Save(slot) => request_save(slot)
        }
    }
}

system tick in logic {
    score.points += add_points(1)
}
```

```fx
// double_score.fx（模组：把加分翻倍）
module double_score : sim
use game.add_points

patch double_gain on add_points at expr #gain {
    map(v) { v * 2 }
}
```

## 检查模式输出

直接传入源文件时，`fauxc` 依次执行词法分析、语法分析、名字解析、类型检查、补丁绑定、织入与字节码生成。全部通过后打印统计摘要，并以退出码 `0` 结束：

```text
fauxc game.fx double_score.fx
```

```text
5 个模块，63 个声明，148 处名字已解析
类型：43 个表达式
补丁：
    double_score.double_gain → game.add_points（节点 13）
签名：7 个结构，1 个枚举，44 个函数，0 个常量，2 个注册表
指令：7 个函数，83 条；每帧 2 个系统
```

其中 `补丁：` 下列出每条补丁绑定的 `补丁模块.补丁名 → 目标模块.目标名`，括号内标明补丁落在整个声明边界还是函数体内的具体节点编号上。

## 导出核心形：`fauxc emit`

`fauxc emit` 在通过前端检查后，为每个模块在 `-o` 指定的目录中写出 `<模块名>.json` 核心形制品（例如 `game.json`、`double_score.json`），供装载管线（`pipeline/`）和 Lean 4 核心形参考实现（`formal/`）消费：

```text
fauxc emit game.fx --mod double_score.fx -o out/core
```

未提供 `-o` 目录或编译检查未通过时，向标准错误输出原因并返回非零退出码。

## 运行模式：`fauxc run`

`fauxc run` 在通过检查并生成字节码后，执行数据阶段装载、运行可选的开局函数，随后逐帧步进模拟与表现域系统。一帧内部的执行次序、出箱发布、回滚与燃料规则见 [一帧怎样运行](../game/running.md)。

### 选项说明

- `--mod <文件>`：将该源文件标记为模组并加入本次编译。可以重复出现多次；当两个补丁之间没有显式先后约束时，命令行中排在前面的模组在外层。被标记为模组的模块会在运行期计燃料，出错时故障记录也会标出它属于模组。
- `--call <函数>`：在推进第 0 帧之前先调用一次指定的无参函数（使用全限定名，如 `game.setup`），作为一次单独提交的开局布置；调用成功后会打印该期间提交的 `print` 输出以及该函数的返回值（JSON 格式）。
- `--frames <帧数>`：推进的帧数，省略时默认为 `60`。
- `--input <帧>:<类型>:<JSON>`：在指定帧送入一条输入，可重复写多次。`<帧>` 从 `0` 开始，在推进该帧之前与当前帧号比对；`<类型>` 写类型名或 `模块.类型名`（如 `Command` 或 `game.Command`）；`<JSON>` 格式见下文。
- `--save-dir <目录>`：指定磁盘存档沙盒目录，帧提交后履行存档请求时写入该目录下的 `.fauxsave.json` 文件。
- `--load-save <槽名或文件路径>`：开局前从指定槽名（配合 `--save-dir`）或存档文件恢复会话状态。
- `--dump`：运行结束后把当前完整会话状态以单行 JSON 打印到标准输出。

### 正常输出与故障输出

`fauxc run` 先打印与检查模式相同的编译摘要，随后按提交顺序打印 `std.core.print` 产生的已提交输出（装载期、`--call` 期间以及各已提交帧）与 `--call` 返回值，接着输出最终帧号，并逐行列出外壳处理记录（如存档结果）与表现域错误（如有）。例如运行 `game.fx` 并在第 2 帧送入存档指令：

```text
fauxc run game.fx \
    --frames 5 --input '2:Command:{"Save":["slot1"]}'
```

末尾的运行输出为：

```text
运行到第 5 帧
    第 2 帧：已存档到「slot1」
```

会话初始位于第 `0` 帧，`--input` 的帧号、外壳记录里的帧号和故障记录里的帧号都是那一帧开始时的帧号。如果挂入一个篡改存档槽位的模组（见 [权限边界](../mods/permissions.md)），外壳会记录拒绝原因：

```text
运行到第 5 帧
    第 2 帧：拒绝存档。票是发给「slot1」的，请求写的是「../../elsewhere」
```

模拟域中发生运行时故障时，整帧回滚并停止继续推进，随后打印故障位置与最终停住的帧号。例如某模组 `broken.fx` 在第 3 帧触发整数除零：

```text
第 3 帧出了故障：整数除以零
    在 broken.fx:7:49（函数 broken.bad_avg，模块 broken，模组）
    这一帧没有提交，状态停在帧首。
运行到第 3 帧
```

编译失败、数据阶段装载失败或 `--call` 阶段出故障时，错误信息输出到标准错误并返回非零退出码；模拟推进期间触发的运行时故障会如上完整报告状态并以正常退出码结束。

## `--input` 的 JSON 写法

`--input` 的第三段按目标 Faux 类型的结构解析 JSON：

| Faux 类型 | JSON 写法 | 示例 |
| :--- | :--- | :--- |
| 整数、`Wrap<T>`、`Sat<T>`、`fix`、`f32`、`f64` | 数字 | `10`、`0.5` |
| `bool`、`Text` | 布尔或字符串 | `true`、`"slot1"` |
| `Entity` | 整数实体编号 | `12` |
| `Id<R>`（注册表条目） | 条目名字符串 | `"apple"`、`"potion"` |
| `T?`（可选值） | `null` 或内部值 | `null`、`"apple"` |
| 数组 `[T]`、`[T; N]`、元组 `(A, B)` | JSON 数组 | `["apple", 2]` |
| 结构体 | JSON 对象（含全部字段） | `{"x":10,"y":12}` |
| 无字段外部结构（如 `SaveSlot`） | 字符串 | `"slot1"` |
| 无负载枚举变体 | 变体名字符串或空数组对象 | `"Idle"` 或 `{"Idle":[]}` |
| 带负载枚举变体 | 单键对象 `{"变体名":[数据…]}` | `{"Save":["slot1"]}`、`{"Add":[10]}` |

## `--dump` 的状态 JSON

加上 `--dump` 后，结尾输出的 JSON 对象包含以下顶层字段：

| 字段 | 含义 |
| :--- | :--- |
| `frame` | 当前已提交帧号 |
| `fault` | 若因故障停机则为故障记录对象（含 `kind`、`segment`、`semanticSite`、`message`、`module`、`file`、`line`、`col`、`function`、`frame`、`isMod`），否则为 `null` |
| `resources` | 各模块级 `var` 状态根的当前值，按状态根名索引 |
| `entities` | 全部存活实体数组，每项含 `id` 及各已安装组件的键值 |
| `registries` | 冻结后的各注册表内容，按注册表名与条目名嵌套 |
| `events` | 上一个已提交帧中公开的事件列表，每项含 `type` 与 `data` |
| `overlay` | 表现域系统在上一帧发出的绘制与面板请求列表，每项含 `call` 与 `args` |
| `viewErrors` | 表现域系统在上一帧触发的错误记录数组 |
| `output` | 已提交的 `std.core.print` 输出行数组 |
| `log` | 外壳处理外部请求（如存档）产生的日志数组 |
| `tasks` | 当前尚未结束、等待后续帧继续的任务数量 |
| `mods` | 本次运行的模组模块名列表 |

## 错误报告

编译期任一阶段出错时，错误信息统一按 `路径:行:列: 原因` 输出到标准错误，程序返回非零退出码。可能报告的错误包括：

- 词法错误：字符串未结束、不认识的转义字符、非法字符。
- 语法错误：缺少预期符号或名字、语句未正常结束、不认识的声明关键字、不认识的选择器或补丁形式、`extern` 后未接 `fn` 或 `struct`、`at expr` 后未接 `#名`、`guard` 条件后缺少 `else`、同一声明内锚点名重复等。
- 名字与绑定错误：模块或声明重复定义、导入的模块或符号不存在、找不到类型/名字/数据阶段/系统阶段、声明形式不认识或子句不符、枚举无此变体、模式中枚举变体未带枚举名、注册表无此条目或重复定义、对非枚举类型扩展变体、目标节点处不存在 `host.` 引用的局部变量、找不到可打补丁的目标、选择器里的名字在目标模块中找不到，以及选择器未恰好命中一处。
- 类型、位置与所有权错误：变量声明缺少初值、模块级 `var` 初值读取会话状态、普通 `let`/`var` 使用了可能对不上的模式、类型不匹配（含按位置或所有权传参时 `T` 与 `T?` 不一致）、类型下标中的名字同时解析为类型和值、关联位置不是静态状态路径、写入不可写位置、`&` 或 `move` 未直接写在实参前、不带条件的 `alias` 右侧以 `?` 结尾、同一次调用传入两个编译期可见的重叠 `inout` 实参、使用已 `move` 的变量、在循环内 `move` 循环外变量、复制 `unique struct` 值、对 `Map` 直接遍历，以及 `move host.x`。
- 分支、出口与覆盖错误：循环外使用 `break` / `continue`、`guard` 的 `else` 块可能走到末尾、在 `defer` 块里写 `return` / `break` / `continue` / `yield`、在 `before` / `after` 补丁里使用 `return`、包住 `let` 语句的 `around` / `replace` 未能证明每条正常路径恰好执行一次 `next()`、`match` 未覆盖全部情况或存在无新情况的冗余分支、模组 `case` 分支未覆盖原分支未接住的情况。
- 域与字面量错误：在 `view` 域修改模块状态或执行实体增删、组件增删、`emit`、`start`、`schedule`；在 `any` / `gpu` 域访问会话状态；在 `any` / `gpu` 域写未标注类型的小数字面量。
- 补丁接口错误：补丁参数个数/类型/传递方式与目标节点不符、`next` 实参与目标节点不符、对赋值左侧或取位置一侧打补丁、可交换修改（`add` / `scale` / `at_least` / `at_most`）的量不是常量表达式、`when` 条件不是 `bool` 或改写世界、先后约束成环。

名字解析与类型检查阶段若发现多处错误，会按文件和行列排序后全部列出，并在末尾汇总错误总数。

接下来读什么：[术语表](../glossary.md) 或 [运行《潮庭》](../game/playing-tidegarden.md)。
