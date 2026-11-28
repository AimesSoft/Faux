# 控制流

本页介绍 Faux 的分支、条件列表、`guard`、循环、分支类型合并、`defer` 以及 `with` 块。

## `if` 与条件列表

`if` 是一个表达式，可以产生值，也可以用来做分支控制。它的条件是一个逗号分隔的条件列表，按从左到右的顺序依次求值；前一项不成立时，后面的项不会求值。

条件列表里可以混写三种子句：

- 普通布尔表达式，例如 `door.locked`
- `let 模式 = 值`：当右侧可选值缺失或模式不匹配时为假；成立时绑定的变量在后续条件与分支体内可见
- `alias 名 = 位置`：当右侧可选位置缺失时为假；成立时绑定那个位置（见 [位置与别名](places.md)）

```fx
module demo.control : sim

component Door { locked: bool, key_id: i32? }

fn try_unlock(door_id: Entity, key: i32) -> bool {
    guard alias door = door_id[Door]? else { return false }
    // 先判断门是否上锁，成立再拆开可选的钥匙编号
    if door.locked, let need = door.key_id {
        if need != key { return false }
        door.locked = false
    }
    true
}
```

## `guard ... else`

`guard` 同样接受逗号分隔的条件列表，用来把前置检查放在函数或循环体开头，减少嵌套。任意条件不成立时进入 `else` 块，并必须离开当前流程（例如 `return`、`continue` 或 `break`）；条件全部成立时，其中由 `let` 或 `alias` 绑定的名字在 `guard` 之后的整段代码里直接可用：

```fx
component Bag { coins: i32 }

fn spend(id: Entity, cost: i32) -> bool {
    guard alias bag = id[Bag]?, bag.coins >= cost else { return false }
    bag.coins -= cost
    true
}
```

## 循环：`for`、`while`、`loop`

- `for 模式 in 序列` 用于遍历整数区间（`0..n`，左闭右开）、数组、`OrderedMap`、`Set`、注册表、查询结果、输入队列（`inputs(T)`）与事件队列（`events(T)`）：

```fx
fn sum_to(n: i32) -> i32 {
    var total = 0
    for i in 0..n {
        total += i
    }
    total
}
```

- `while` 接受与 `if` 相同的条件列表，条件不成立时退出循环。
- `loop` 表示无限循环，通常配合 `break`、`return` 或任务中的 `yield` 使用。
- `break` 跳出当前循环，`continue` 进入下一轮；两者只能出现在循环内部。

## 分支类型与提前退出

`if` 和 `match` 可以作为表达式产生值，各分支类型的合并遵循两条规则：

- 中途执行 `return`、`break`、`continue`，或进入没有 `break` 的 `loop` 的分支不会走到末尾、不产生值，因此不参与分支类型的合并。
- 其余分支按统一类型合并，且与分支的先后顺序无关：只要一支是 `T`、另一支是 `T?`，整体就会合并为 `T?`。

`guard` 语句的 `else` 块同样要求必须走不到末尾，即每条路径都必须以 `return`、`break`、`continue` 或无 `break` 的 `loop` 结束。

## 离开块时清理：`defer`

`defer { ... }` 在执行到该语句时登记清理块，离开所在块时按登记的逆序执行：

```fx
module demo.defer_ex : sim

resource trace { steps: [Text] }

fn run_step(early: bool) -> i32 {
    world.trace.steps.push("进入")
    defer { world.trace.steps.push("清理 A") }
    defer { world.trace.steps.push("清理 B") }
    if early {
        world.trace.steps.push("提前返回")
        return 1
    }
    defer { world.trace.steps.push("清理 C") }
    world.trace.steps.push("正常结束")
    2
}

fn demo() -> i32 {
    let a = run_step(true)
    let b = run_step(false)
    for s in world.trace.steps {
        print(s)
    }
    a + b
}
```

运行 `fauxc run std/core.fx defer_ex.fx --call demo.defer_ex.demo --frames 0` 会依次打印：

```text
进入
提前返回
清理 B
清理 A
进入
正常结束
清理 C
清理 B
清理 A
3
```

`defer` 遵循五条规则：

- **按执行顺序登记、逆序执行**：`run_step(true)` 在 `defer { ... "清理 C" }` 之前返回，所以只执行已登记的 `清理 B` 和 `清理 A`。
- **离开块的触发条件**：正常走出块、`return`、`break` 和 `continue` 都算离开所在块，都会触发已登记的 `defer`。
- **`yield` 不算离开**：任务在块内执行 `yield` 挂起时不会运行 `defer`，待后续帧恢复并真正离开该块时才执行。
- **故障时不执行**：触发运行时故障时，整帧直接回滚到帧首检查点，不执行已登记的 `defer`。
- **禁止非局部跳转**：`defer` 块里不能写 `return`、`break`、`continue` 或 `yield`，编译器会直接拒绝。

## `with` 块

`with 名 = 来源 { ... }` 用于在块内取得一个不可逃逸的有作用域值（如外壳签发的存档权限票据），该值只能在这个块内使用或向下传递：

```fx
use std.shell
use std.shell.{SaveSlot, SaveTicket}

fn save_to(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        shell.write_save(move ticket, slot, world.snapshot())
    }
}
```

关于模式匹配 `match`，见下一页 [结构与枚举](structs-and-enums.md)。

接下来读什么：[结构与枚举](structs-and-enums.md)。
