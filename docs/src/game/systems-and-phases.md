# 系统与阶段

本页介绍如何用 `std.game` 导出的声明形式 `phase` 与 `system` 划分一帧的执行阶段、声明每帧运行的逻辑，以及先后约束如何决定串行执行顺序。

## 声明阶段：`phase`

`phase` 和 `system` 是 `std.game` 导出的两种声明形式，分别把条目登记到 `Phases` 和 `Systems` 注册表（声明形式的一般规则见 [类型下标与声明形式](../tour/type-index-and-forms.md)）。模块必须先 `use std.game.*` 才能使用它们。

游戏每帧按固定次序推进各个子系统，例如先消费玩家输入，再运行核心逻辑，最后做清理结算。阶段用 `phase` 声明，并用 `after` 或 `before` 排定顺序：

```fx
module game.systems_ex : sim
use std.game.*

struct ClockState { tick: i32 }
var clock: ClockState = default
struct Health { hp: i32, max_hp: i32 }
impl Component for Health {}

phase input
phase logic after input
phase cleanup after logic
```

表现域模块引入 `std.game` 后同样可以声明自己的阶段，例如渲染模块可以声明 `phase overlay` 供表现层叠加绘制使用。

## 声明系统：`system`

系统用 `system 名字 in 阶段` 声明，不接受参数也没有返回值。展开后它就是一个同名无参函数加上 `Systems` 注册表里的一条登记，因此补丁照常按函数名寻址。同阶段内的系统用 `before`、`after` 或 `after optional` 排定相对顺序：

```fx
system advance_clock in logic touches clock {
    clock.tick += 1
}

system regen in logic after advance_clock {
    for (_, health) in query1::<&Health>() {
        health.hp = min(health.max_hp, health.hp + 1)
    }
}
```

模组引入 `std.game` 后可以把新系统插进本体已有的阶段和系统之间，例如在 `logic` 阶段中 `regen` 之前插入一个低血量加速回复系统：

```fx
module extra_regen : sim
use std.game.*
use game.systems_ex.*

system boost in logic before regen {
    for (_, health) in query1::<&Health>() {
        if health.hp < health.max_hp / 2 {
            health.hp += 2
        }
    }
}
```

全语言所有的先后约束遵循同一条规则：`before X` 与 `after X` 要求目标 `X` 存在，否则是加载错误；写成 `before optional X` 或 `after optional X` 时，才允许 `X` 所属的模组缺席。在场约束形成环时加载报错。

系统也可以在签名后附带可选断言 `touches ...`（如上面的 `touches clock`），让编译器核验本系统源码自己接触的模块状态或组件；未写时编译器会自动推导（见 [函数与传递方式](../tour/functions.md)）。

## 串行参考顺序与并行优化

每一帧首先固定本帧有序的外部输入，然后按声明的阶段顺序、阶段内系统的偏序以及稳定平局键，确定出一条唯一的串行运行历史。

同阶段内没有偏序关系的两个系统，如果彼此读写不冲突且不影响随机流、出生序号和事件次序，运行时可以并行执行；但并行调度必须与这条串行参考历史产生完全一致的提交状态、任务历史、效果序列和首个故障。

接下来读什么：[事件与持久动作](events.md)。
