# 扩展结构与枚举

本页介绍如何用 `extend` 给已有结构体或组件加字段，以及给已有枚举加变体和回退映射。

## 本体：组件与状态枚举

先看一个极小的本体模块 `game.actor`：角色只有一个血量字段，状态只有 `Idle` 和 `Rest` 两种：

```fx
module game.actor : sim
use std.game.*

struct Hero { hp: i32 }
impl Component for Hero {}
enum State { Idle, Rest }

fn act(hero: inout Hero, state: State) {
    match state {
        State.Idle => {}
        State.Rest => { hero.hp += 5 }
    }
}
```

## 给结构体或组件加字段

用 `extend 类型名 { 字段: 类型 = 默认值 }` 可以向任意既有结构体（包括用作组件、事件或模块状态承载类型的结构体）添加新字段；扩展模块状态时，目标是承载该状态的结构体类型名，而不是 `var` 状态根的名字。扩展字段必须带默认值：

```fx
module guard_mod : sim
use game.actor.{Hero, State, act}

extend Hero { shield: i32 = 0 }
```

类型扩展在代码织入之前闭合：

- 本体或其他模组里原本构造 `Hero { hp: 10 }` 的每一处代码，都会自动补齐 `shield: 0`，不需要修改原构造点。
- 新增的 `shield` 此后就是 `Hero` 值本身的一部分，随它一同复制、离开原容器、比较相等和写入存档。
- 模组随后可以像访问原生字段一样读写 `hero.shield`。

## 给枚举加变体与回退映射

给已有枚举添加新变体同样使用 `extend`，并用 `else` 附带一个纯转换回退；接着可以用 `at match 枚举名` 加 `case` 分支给特定的 `match` 写出专门逻辑：

```fx
extend State { Guard(i32) else State.Idle }

patch handle_guard on act at match State {
    case State.Guard(amount) {
        host.hero.shield += amount
    }
}
```

需要把新变体的负载转换给旧分支时，可以给负载起名字并在 `else` 中使用它。下面的例子把新增的 `Dash(speed)` 回退为双倍速度的 `Move`：

```fx
// 本体
module game.move : sim

enum MoveState { Idle, Move(i32) }

fn speed_of(s: MoveState) -> i32 {
    match s {
        MoveState.Idle => 0
        MoveState.Move(n) => n
    }
}
```

```fx
// 模组
module dash_mod : sim
use game.move.{MoveState, speed_of}

extend MoveState { Dash(speed: i32) else MoveState.Move(speed * 2) }
```

调用 `speed_of(MoveState.Dash(4))` 时会借用 `MoveState.Move(8)` 的分支返回 `8`，但 `MoveState.Dash(4) == MoveState.Move(8)` 依然为 `false`。`else` 回退表达了两层含义：

1. 游戏中遇到没有专门处理新变体的穷尽 `match` 时，借用回退变体对应的分支去执行。
2. 回退只用来选分支和构造该分支所需的输入，不会改变值本身：它的真实 tag 依然是新变体，与回退变体比较不相等，存档里保存的也是新变体。

执行 `match` 时遵循固定的求值顺序：被匹配的值只求值一次，依次尝试原有的各个分支，再尝试模组用 `case` 补充的分支；全都未命中时，才求值新变体声明的 `else` 回退，并用回退结果再比对一遍。

因为模组用 `case` 加上的分支排在原有分支之后，它只能接住原有分支没有接住的情况；如果某个 `case` 的模式已经被原有分支全部覆盖，编译器会报错。

因为 `else` 回退在模组卸载时还会用来把存档里残留的新变体改写为旧变体（见 [故障与卸载迁移](failure-and-uninstall.md)），所以回退表达式必须是不依赖会话状态的纯转换。

## 内容种类优先用注册表

要新增物品、方块、道具、配方这类内容条目时，应使用开放注册表（`registry` + `define`，见 [第一个模组：纯内容包](first-mod.md)），而不是把大量内容塞进一个控制流枚举。`extend enum` 更适合数量有限、参与状态机分支的枚举（例如上面的 `State`）。

接下来读什么：[可交换的数值修改](adjustments.md)。
