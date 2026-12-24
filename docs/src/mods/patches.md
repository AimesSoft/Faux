# 补丁基础

本页介绍如何用 `patch` 包裹已有函数，理解 `around` 与 `next` 的行为，使用 `before`、`after`、`map`、`replace` 四种简写与条件补丁 `when`，以及给已登记的条目打补丁。

## 本体：一个极小的战斗模块

下面的本体模块定义了血量组件、记录状态、扣血函数以及两个基础数值函数：

```fx
module game.combat : sim
use std.game.*

struct Health { hp: i32 }
impl Component for Health {}
struct LogState { hits: i32, last_speed: i32 }
var log: LogState = default

fn base_speed() -> i32 { 10 }
fn armor_cap() -> i32 { 5 }

fn damage(target: Entity, amount: i32) {
    guard alias health = target[Health]? else { return }
    health.hp = max(0, health.hp - amount)
}
```

## 包裹一个函数：`around` 与 `next`

当模组需要改写本体（或其他模组）某个函数的行为时，用 `patch 名字 on 目标` 声明一个补丁。不带 `at` 子句时，补丁落在目标函数的边界上。

下面的 `armor_mod` 包裹了 `damage`，把大于 1 的伤害减半：

```fx
module armor_mod : sim
use game.combat.{Health, log, base_speed, armor_cap, damage}

patch halve_damage on damage {
    around(target, amount) {
        if amount <= 1 { return next(target, amount) }
        next(target, amount / 2)
    }
}
```

`around` 是唯一的基础代码通知形式，其余简写都等价于它的特例：

- 参数列表 `(target, amount)` 接收传给目标函数的实参；若有返回值可写出 `-> 返回类型`，其类型必须与被包节点一致。
- `next(...)` 代表执行被包住的下游（同一节点上排在后面的其他补丁及本体实现）。在 `around` 里可以调用 `next` 零次（跳过原逻辑）、一次或多次，也可以改传参数（如 `next(target, amount / 2)`）。传给 `next(...)` 的每个实参按被包节点的参数规则逐个检查：按值传递时 `T` 可以自动抬升为 `T?`，而位置（`&x`）与所有权（`move x`）要求类型完全一致。
- `next` 不是普通值，不能存进结构体或返回；它是可重复执行的词法下游，不是控制栈续体。如果某个参数是 `own` 不可复制资源，所有权检查会自动阻止用同一份实参调两次 `next`。
- 直接按名字调用 `damage(...)` 与调用 `next(...)` 不同：按名字调用会从 `damage` 完整补丁链的最外层重新进入（包括当前补丁自己），而 `next` 只往下走剩余的链。
- 补丁交回的是值。选中的节点如果是赋值语句的左侧，或者位于被取位置（`alias`、`&`）的那一侧，不能对其打补丁。

## 简写形式：`before`、`after`、`map`、`replace`

不需要手动支配 `next` 时，可以使用更直接的简写：

| 简写 | 含义 |
| :--- | :--- |
| `before { ... }` | 在下游执行前运行一段代码，随后按原参数进入下游 |
| `after { ... }` 或 `after(r) { ... }` | 在下游正常返回后执行（包括提前 `return` 产生的正常返回；发生故障或挂起时不执行） |
| `map(r) { ... }` | 接收下游的返回值 `r`，返回变换后的新值 |
| `replace(params...) { ... }` | 直接替代下游，不进入原实现 |

接着在同一个 `armor_mod` 模块中写四个简写补丁：

```fx
const double_speed: bool = true

patch count_hit on damage {
    before {
        log.hits += 1
    }
}

patch fast_move when double_speed on base_speed {
    map(speed) { speed * 2 }
}

patch record_speed on base_speed {
    after(r) {
        log.last_speed = r
    }
}

patch higher_cap on armor_cap {
    replace() { 20 }
}
```

在 `map` 或 `before` 等没有列出原函数参数的简写里，若需要读取目标函数的参数或宿主局部变量，可通过 `host.` 前缀访问（见 [选择器与宿主变量](selectors.md)）。

## 补丁体内的 `return`、`break` 与 `continue`

- 在 `around`、`replace`、`map` 与 `case` 中，`return v` 交出的是被包节点的返回值，类型必须与被包节点一致，不会直接从宿主外层函数返回。
- `before` 与 `after` 不交出结果，不能在里面写 `return`。
- 补丁体里的 `break` 和 `continue` 只对补丁体自己内部的循环有效，不能直接跳出宿主函数的循环。

## 条件补丁：`when`

如果某个补丁只希望在特定条件成立时生效，可以在 `on` 之前加 `when` 子句（如上面的 `patch fast_move when double_speed on base_speed`）。`when` 后的条件表达式必须是 `bool` 类型且不能修改状态；条件为 `false` 时，该补丁跳过自身逻辑直接进入下游。

## 给已登记的条目打补丁

除了函数，模组也可以给本体已登记的条目打补丁，目标写成 `注册表.名字`，写法与给函数打补丁相同。承接 [数据阶段](../game/data-stages.md) 中的 `game.items`，给面包加价可以写成：

```fx
module sturdy_bread : sim
use game.items.*

patch pricier on Items.bread {
    map(item) { item with { price: item.price + 2 } }
}
```

`map` 拿到的是条目现在的内容，交回新的内容；`item with { 字段: 新值 }` 会复制一份并替换写出的字段，没写的字段保持不变。

条目补丁遵循以下规则：

- 条目相当于一个没有参数的函数，内容就是它的返回值，因此 `around() { ... next() ... }`、`replace() { ... }`、`when` 与 `order`（见 [顺序与冲突](ordering-and-conflicts.md)）都照常适用。
- 多个模组修改同一个条目时会一层层套上去，后一层看到的是前一层改过的内容；修改的是不同字段时，两边的改动都会留下。可交换的 `add`、`scale` 等（见 [可交换的数值修改](adjustments.md)）只能用在数值上，不能直接用在整个条目上。
- 目标不存在时，加载前就会报错。在生成器里用 `define 注册表[文本]` 算出名字的条目没有固定名字，不能直接作为目标；要改这类条目，需要给那个生成器或它调用的函数打补丁。

接下来读什么：[选择器与宿主变量](selectors.md)。
