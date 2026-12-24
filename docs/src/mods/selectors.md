# 选择器与宿主变量

本页介绍如何用 `at` 选择器定位函数体内部的单个节点、用 `#名` 与 `#名:` 标记表达式或语句锚点、用 `host.` 访问宿主作用域里的变量，以及选择器在编译、加载与本体升级时的绑定机制。

## 选中函数体内部的一处

在 `patch 名字 on 目标` 之后加上 `at 选择器`，就可以把补丁落在函数体内的某一个节点上，而不需要重写整个函数。支持的选择器包括：

| 选择器写法 | 选中的节点 |
| :--- | :--- |
| `at call f` 或 `at call f[2]` | 函数体内对 `f` 的那次调用（内层施用节点，实参已求值）；不写序号时要求恰好匹配一处 |
| `at #名` | 按 `#名`（表达式锚点）或 `#名:`（语句锚点）所标节点自身种类绑定 |
| `at expr #名` | 用 `#名` 标记的整棵表达式节点，或用 `#名:` 标记的整条语句节点 |
| `at match 枚举名` | 函数体内匹配该枚举的 `match` 表达式（配合 `case` 增加分支） |
| `at init 局部名` | 某个局部变量的初值表达式 |

## 本体与补丁示例

先看一个极小的本体模块 `game.combat`：`attack` 内部调用了一次 `hit_bonus(level)`，并用 `#base` 标记了总伤害表达式：

```fx
module game.combat : sim
use std.game.*

struct Hero { hp: i32, power: i32 }
impl Component for Hero {}

fn hit_bonus(level: i32) -> i32 {
    level * 2
}

fn attack(attacker: Entity, target: Entity, level: i32) {
    guard let hero = attacker[Hero]? else { return }
    guard alias foe = target[Hero]? else { return }
    let base = #base (hero.power + hit_bonus(level))
    foe.hp = max(0, foe.hp - base)
}
```

模组 `crit_mod` 分别用 `at call hit_bonus` 和 `at expr #base` 改写 `attack` 内部的两处计算：

```fx
module crit_mod : sim
use game.combat.{attack, hit_bonus}

// 包裹 attack 内部对 hit_bonus 的那次调用，并读取宿主局部变量 hero
patch power_bonus on attack at call hit_bonus {
    around(level) -> i32 {
        next(level) + host.hero.power
    }
}

// 包裹 #base 标记的整个表达式，将结果翻倍
patch double_base on attack at expr #base {
    map(dmg) { dmg * 2 }
}
```

### `at call` 的求值时机与参数列表

`at call` 选中调用的内层节点：进入补丁时，目标函数与实参都已求值完毕。不调用 `next` 不会撤销实参表达式已经产生的副作用；调用多次 `next` 也不会把实参表达式重新求一遍，而是把已求得的值与同一个逻辑位置交给下游（也可以按原签名显式改传实参）。

`at call f` 对应补丁的参数列表由 `f` 的声明决定：按声明顺序逐个对应，类型取这次调用实际确定的具体类型，传递方式（按值、`ref`、`inout`、`own`）保持不变。写成 `x.f(...)` 形式的方法调用中，接收者 `x` 排在第一个参数位；调用处省略、使用了默认值的参数也包含在参数列表里。

如果函数体里多次调用同一个函数，可以用序号（从 `1` 起）选中特定一次：

```fx
// 本体
module base : sim

fn step(x: i32) -> i32 { x + 1 }

fn twice(x: i32) -> i32 {
    let a = step(x)
    step(a)
}
```

```fx
// 模组：只改第二次调用 step
module boost_mod : sim
use base.twice

patch boost_second on twice at call step[2] {
    around(x) -> i32 { next(x) * 10 }
}
```

### 表达式锚点：`#名` 与 `at expr #名`

本体作者可以在表达式前写 `#名` 给出一个承诺跨版本保持的稳定节点（要标记更大的表达式就加括号，如 `#base (a + b)`）。与 `at call` 不同，`at expr #名`（或 `at #名`）选中整棵外层表达式：`around` 里如果不调用 `next()`，原表达式及其所有子表达式都不会求值；调用两次 `next()` 则会从头求值两次。

### 语句标签：`#名:` 与 `at #名`

在语句前写 `#名:` 可以把整条语句标成具名节点。冒号区分语句标签（`#名: 语句`）与表达式标签（`#名 表达式`），换行不改变含义；同一个声明里锚点的名字不能重复。

允许用 `#名:` 标记的语句包括：赋值、`let`、表达式语句、`if`、`for`、`while`、`loop` 和 `return`。

用 `at #名`（或 `at expr #名`）选中语句节点时，遵循以下规则：

- `next()` 执行整条被包语句，不交出值。
- 可用的通知形式是 `before`、`after`、`around`、`replace`，均不接收参数，也不交出结果。
- 被包住的 `let` 语句引入的名字在后面的语句中仍然可见；因此包住 `let` 语句的 `around` 和 `replace` 必须能证明每条正常路径恰好执行一次 `next()`，否则编译报错。如果只想改写 `let` 的初值而不包住整条语句，改用 `at init 名字`。

下面的本体模块 `game.pipeline` 分别用 `#calc:` 标记了一条 `let` 语句、用 `#record:` 标记了一条表达式语句，模组 `trace_mod` 用 `at #calc` 和 `at #record` 在两处插桩：

```fx
// pipeline.fx（本体）
module game.pipeline : sim

struct TraceState { items: [Text] }
var trace: TraceState = default

fn execute(x: i32) -> i32 {
    #calc: let doubled = x * 2
    #record: trace.items.push("值=" + format(doubled))
    doubled
}

fn demo() -> i32 {
    let v = execute(6)
    for line in trace.items {
        print(line)
    }
    v
}
```

```fx
// trace_mod.fx（模组）
module trace_mod : sim
use game.pipeline.{trace, execute}

patch around_calc on execute at #calc {
    around() {
        trace.items.push("准备计算")
        next()
    }
}

patch around_record on execute at #record {
    before {
        trace.items.push("记录前")
    }
    after {
        trace.items.push("记录后")
    }
}
```

运行 `fauxc run std/core.fx pipeline.fx --mod trace_mod.fx --call game.pipeline.demo --frames 0`，输出为：

```text
准备计算
记录前
值=12
记录后
12
```

## 访问宿主变量：`host.`

在补丁体内部访问被包位置上可见的宿主变量，必须带 `host.` 前缀：

- 在函数体内补丁（如上面的 `power_bonus`）里，`host.hero` 引用该调用点上可见的宿主局部变量 `hero`。
- 在函数边界补丁（例如 `map(r)`）里，`host.参数名` 引用被包函数的参数。

强制使用 `host.` 前缀后，补丁自己声明的变量不会和宿主变量重名冲突。如果目标位置上并不存在这个宿主名字，编译器会直接报错。

补丁体在织入后直接排进被包节点所在的函数里，与宿主共用变量槽：因此 `host.x` 就是宿主的那个变量本身，在补丁里写 `yield` 也与宿主自己写的没有区别。补丁可以读取、改写或按位置转发 `host.x`，但不能 `move host.x`；如果要接管宿主某个值的所有权，应当包住接收它的那次调用，从补丁的参数里获取。

## 绑定何时发生，以及本体升级后会怎样

选择器和 `host.` 的查找不是在加载模组时临时搜索文本，而是分两步完成：

1. 编译模组时解析一次：对着模组针对的那个本体版本（在未织入其他模组、未做常量折叠的语法表示上）解析选择器和 `host.`。选择器里的名字按本体那个模块的视角查找，而不是按模组模块的 `use` 列表查找。解析结果——节点的持久编号、节点类型，以及 `host.` 用到的每个槽的类型和用法（读、写、取位置、消耗）——一起写入制品。
2. 加载模组时按编号核对：加载器直接按持久编号绑定并核对签名与槽记录。本体升级后，旧编号沿本体附带的迁移记录对应到新版本；对应不上或出现拆分歧义（例如本体把一处计算拆成了两步）时精确报错，不按行号或相似度猜测。因此本体别处新增了一次同名调用，或在外面多套了一层同名局部变量，都不会让旧模组悄悄改到别处。

同样因为绑定总是在各自未织入的语法表示上进行，模组甲往某函数里插了一次 `step` 调用，不会变成模组乙眼里的“第二次调用”。

接下来读什么：[扩展结构与枚举](extending-types.md)。
