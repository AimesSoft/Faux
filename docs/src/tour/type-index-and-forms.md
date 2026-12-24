# 类型下标与声明形式

本页介绍两项供通用程序与库使用的机制：按类型取下标（`TypeIndex`），以及由模块导出的声明形式（`form`）与可缺席注册表引用（`R.x?`）。

## 按类型取下标：`TypeIndex`

`std.core` 自动引入以下接口：

```fx
interface TypeIndex<T> {
    type Store: Index<Self>
    alias store: Store
}
```

其中 `type Store` 是按 `Self` 取下标的容器类型，`alias store` 是关联位置。关联位置不是函数：实现里只能写一条静态位置路径——一个模块状态根（可以是泛型状态根的实例）加上零个或多个字段投影，不能包含函数调用或运行期表达式。

当下标里写的是类型 `T`、被取下标的值类型为 `S` 时，检查器解析 `S: TypeIndex<T>`，把 `x[T]` 展开为 `store[x]`。如果方括号里的名字在当前作用域里既能解析成类型又能解析成值，检查器直接报错，不作猜测。

由此展开后的读写、可选探测（`x[T]?`）、`alias`、`&`、赋值插入、见证失效和补丁选择器，全部沿用底层容器下标本来的规则，不另立新规则。

下面的例子用泛型状态与 `TypeIndex` 为整数编号挂载按类型分开的属性表：

```fx
module demo.type_index : sim

interface Attr {}
struct Weight { grams: i32 }
struct Label { text: Text }
impl Attr for Weight {}
impl Attr for Label {}

var table<T: Attr>: Map<i32, T> = Map()

impl<T: Attr> TypeIndex<T> for i32 {
    type Store = Map<i32, T>
    alias store = table<T>
}

fn add_grams(w: inout Weight, delta: i32) {
    w.grams += delta
}

fn demo() -> i32 {
    let k = 7
    k[Weight] = Weight { grams: 40 }
    k[Label] = Label { text: "矿石" }
    guard alias w = k[Weight]? else { return 0 }
    add_grams(&w, 15)
    // k[Weight] 与 table<Weight>[k] 指向同一个表项槽位
    table<Weight>[k].grams
}
```

运行 `fauxc run std/core.fx type_index.fx --call demo.type_index.demo --frames 0` 返回 `55`。删除表项后再插回同键时，既有 `alias` 会沿 `Map` 的安装序号规则失效。

关联位置也可以指向具名状态根内的某个字段，例如：

```fx
module demo.field_index : sim

struct Grid { cells: Map<Text, i32> }
struct Score {}
var grid: Grid = default

impl TypeIndex<Score> for Text {
    type Store = Map<Text, i32>
    alias store = grid.cells
}

fn demo() -> i32 {
    let cell = "A1"
    cell[Score] = 9
    cell[Score]? ?? 0
}
```

## 声明形式：`form`

模块定义了记录类型和对应的注册表（`registry`）后，可以用 `form` 导出一种专用的声明写法，供本模块和引入它的其他模块登记条目。

`form 形式名 for 注册表 { 子句关键字: 字段名, ... }` 只列出子句关键字到记录字段的对应关系：

- 不写 `body` 时，声明不带参数表和块，只展开成一条注册表登记 `define 注册表.名字 = 记录 { ... }`。
- 写 `body: 字段名`（对应字段必须为函数类型）时，声明带函数体块（可按字段的函数类型带参数与返回类型），展开为一个同名函数 `fn 名字(...) { ... }` 加上一条 `define` 登记，函数的名字、节点身份和补丁寻址方式与直接写 `fn` 完全相同。
- 子句的值是数据阶段表达式，类型与对应字段一致。当字段类型是 `Id<R>` 或 `[Id<R>]` 时，裸名字 `x` 自动指代 `R.x`。
- 当字段类型是列表 `[Id<R>]` 时，子句里可以写 `optional x`：若条目 `x` 未登记（例如所属模组未安装），该项被忽略，不放进列表；不写 `optional` 时条目缺失会报装载错误。

下面的例子包含两个模块：接口模块 `ops.api` 声明分组与命令两个注册表和对应的声明形式，应用模块 `ops.app` 引入并使用它们：

```fx
// ops_api.fx
module ops.api : sim

struct Group {
    priority: i32
}
registry Groups: Group
form group for Groups {
    rank: priority
}

struct Command {
    run: escaping sim fn(i32) -> i32
    group: Id<Groups>
    deps: [Id<Commands>]
}
registry Commands: Command
form command for Commands {
    body: run
    in: group
    needs: deps
}
```

```fx
// ops_app.fx
module ops.app : sim
use ops.api.{Groups, Commands, group, command}

group edit rank 10

command inc(x: i32) -> i32 in edit {
    x + 1
}

command double_after(x: i32) -> i32 in edit needs optional missing, inc {
    x * 2
}

fn demo() -> i32 {
    if let key = Commands.double_after? {
        if let _ = Commands.missing? { return -1 }
        return Commands[key].run(6)
    }
    0
}
```

其中 `group edit rank 10` 等价于 `define ops.api.Groups.edit = ops.api.Group { priority: 10 }`；`command double_after(...) ...` 等价于声明函数 `fn double_after(x: i32) -> i32 { x * 2 }` 并登记 `ops.api.Commands.double_after`，由于 `missing` 未登记，其 `deps` 字段只保留 `[Commands.inc]`。运行 `fauxc run std/core.fx ops_api.fx ops_app.fx --call ops.app.demo --frames 0` 返回 `12`。

其他模块（包括模组）引入 `ops.api.command` 后，可以直接用 `command` 登记新条目，也可以用普通的 `patch ... on double_after` 改写既有命令的函数体。

## 可缺席的注册表引用：`R.x?`

在任意表达式里都可以写 `R.x?`（如上面 `ops.app` 中的 `Commands.double_after?` 和 `Commands.missing?`）：

- 条目 `x` 在注册表 `R` 中存在时，得到它的编号（`Id<R>`）；
- 条目不存在（例如所属模组未装载）时，得到 `none`；
- 整体类型为 `Id<R>?`。

不加 `?` 直接写 `R.x` 时，条目必须存在，否则是装载错误。需要留意的是，知道某个键存在并不允许数据阶段生成器绕过因果可见性提前读取该项的内容（见 [数据阶段](../game/data-stages.md)）。

## 与宏的区别

声明形式只能按语言固定的规则展开为“一条注册表条目”或“一个同名函数加一条注册表条目”，导出模块只负责给出子句与字段的映射。它不能生成任意代码，因此不会破坏语法节点身份、词法卫生性或补丁的选择器定位。

接下来读什么：[故障与可选值](faults.md)。
