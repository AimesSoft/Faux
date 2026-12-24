# 事件与持久动作

本页介绍系统间通信所用的事件（`Event`、`emit` 与 `events::<T>()` 的发布和可见规则），以及能跨帧、跨存档延迟执行的持久动作（`action` 与 `schedule`）。

## 事件与段私有出箱

在 `std.game` 中，事件是实现了空接口 `Event` 的普通结构体，用 `emit(...)` 发出。下面的例子在实体血量归零时发出 `Defeated` 事件，同时预约 3 帧后发放金币奖励：

```fx
module game.events_ex : sim
use std.game.*

struct Health { hp: i32 }
impl Component for Health {}
struct WalletState { coins: i32 }
var wallet: WalletState = default

struct Defeated { entity: Entity }
impl Event for Defeated {}

action grant_reward(coins: i32) {
    wallet.coins += coins
}

fn take_damage(target: Entity, amount: i32) {
    guard alias health = target[Health]? else { return }
    health.hp -= amount
    if health.hp <= 0 {
        emit(Defeated { entity: target })
        schedule(grant_reward(50), frames: 3)
        destroy(target)
    }
}
```

事件与状态修改在段内的可见时机不同：

- 模块状态、实体和组件的修改在本执行段内立即可见。
- `emit` 发出的事件先按投递顺序暂存在本段的私有出箱里；本段内读 `events::<T>()` 看不到自己刚发出的事件，避免一边遍历事件一边往里追加引发重入。
- 本段正常返回或 `yield` 挂起时，出箱按顺序公开。
- 如果本段自身发生故障，出箱不公开；如果同帧后续段发生故障，本帧早先已公开的事件随整帧回滚一并撤销。

## 用 `events::<T>()` 读取事件与可见规则

在 `sim` 和 `view` 里都用 `for e in events::<T>()` 读取事件类型 `T` 的只读副本。事件公开后能存活多长，由执行段在一帧里的位置决定：

- 一帧内各执行段按实际执行的先后编号：依次是到期的持久动作、按阶段与约束排好的模拟系统、就绪任务（含本帧新启动的任务）。
- 在 `sim` 里，某一段公开的事件对**本帧排在发布者之后的段**可见，对**下一帧排在发布者位置及之前的段**可见，随后消失。
- 在 `view` 里，`for e in events::<T>()` 读到的是刚提交的那一帧公开的全部事件。
- 外壳在帧提交后也能读到这一帧公开的全部事件；若本帧故障回滚，本帧公开的事件一并撤销。

下面用三个顺序执行的模拟系统和一个表现系统演示这条规则（分别保存为 `events_vis.fx` 和 `events_hud.fx`）：

```fx
// events_vis.fx
module game.events_vis : sim
use std.game.*

struct Alert { round: i32 }
impl Event for Alert {}
struct LogState {
    early_seen: [i32]
    sender_seen: [i32]
    late_seen: [i32]
    round: i32
}
var log: LogState = default

phase first
phase middle after first
phase last after middle

system early in first {
    for e in events::<Alert>() {
        log.early_seen.push(e.round)
    }
}

system sender in middle {
    log.round += 1
    emit(Alert { round: log.round })
    // 本段内看不到刚 emit 的事件；从下一帧起能看到上一帧自己在同一位置发出的事件
    for e in events::<Alert>() {
        log.sender_seen.push(e.round)
    }
}

system late in last {
    for e in events::<Alert>() {
        log.late_seen.push(e.round)
    }
}
```

```fx
// events_hud.fx
module game.events_hud : view
use std.game.*
use game.events_vis.Alert

phase overlay

system show_alerts in overlay {
    for e in events::<Alert>() {
        print("收到警报，回合 " + format(e.round))
    }
}
```

运行 `fauxc run std/core.fx std/game.fx events_vis.fx events_hud.fx --frames 2 --dump`：

- 第 0 帧：`early` 什么也没看到；`sender` 发出 `Alert { round: 1 }`，本段内读不到它，段末公开；`late` 排在 `sender` 之后，看到 `round: 1`；帧提交后 `show_alerts` 读到第 0 帧公开的事件并打印 `收到警报，回合 1`。
- 第 1 帧：`early` 和 `sender` 排在上一帧发布者位置及之前，都看到第 0 帧的 `round: 1`；`sender` 发出 `Alert { round: 2 }` 并在段末公开；`late` 只看到本帧的 `round: 2`（第 0 帧的 `round: 1` 已经过期消失）；帧提交后 `show_alerts` 打印 `收到警报，回合 2`。
- 最终 `log` 的状态为 `early_seen: [1]`、`sender_seen: [1]`、`late_seen: [1, 2]`。

## 持久动作：`action` 与 `schedule`

游戏与模拟程序经常需要延时回调，例如“击败敌人 3 帧后到账奖励”或“拆除建筑 500 帧后退还一半造价”。Faux 不自动持久化普通逃逸闭包，因为匿名闭包可能隐式捕获难以序列化或随版本变化的局部状态。跨帧、跨存档的延迟行为用具名的 `action` 声明，用 `schedule` 预约执行（如上面的 `grant_reward`）。

`action` 是带有稳定行为标识和显式载荷的持久动作。它像普通函数一样可以被补丁拦截；写入存档时保存的是行为标识和参数载荷，而不是字节码或栈帧，卸载对应模组时也能按显式策略清理。

接下来读什么：[任务与挂起](tasks.md)。
