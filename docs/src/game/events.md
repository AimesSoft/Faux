# 事件与持久动作

本页介绍系统间通信所用的事件（`event` 与 `emit`），以及能安全跨帧、跨存档延迟执行的持久动作（`action` 与 `schedule`）。

## 事件与段私有出箱

事件用 `event` 声明，用 `emit` 发出。下面的例子在实体血量归零时发出 `Defeated` 事件，同时预约 3 帧后发放金币奖励：

```fx
module game.events_ex : sim

component Health { hp: i32 }
resource wallet { coins: i32 }

event Defeated { entity: Entity }

action grant_reward(coins: i32) {
    world.wallet.coins += coins
}

fn take_damage(target: Entity, amount: i32) {
    guard alias health = target[Health]? else { return }
    health.hp -= amount
    if health.hp <= 0 {
        emit Defeated { entity: target }
        schedule(grant_reward(50), frames: 3)
        destroy(target)
    }
}
```

事件在可见性上与世界状态有一个刻意区分的规则：

- 实体、组件和资源的修改在本执行段内立即可见。
- `emit` 发出的内部事件不直接写进公开事件队列，而是按投递顺序暂存在本段的私有出箱里；本段内读公开队列看不见自己刚发出的事件，避免一边遍历事件队列一边往里追加引发重入混乱。
- 本段正常返回或 `yield` 挂起时，出箱按顺序发布到公开队列，供后续执行段观察。
- 如果本段自身发生故障，出箱不发布；如果同帧后续段发生故障，本帧早先已发布的事件也会随整帧回滚一并撤销。

## 持久动作：`action` 与 `schedule`

游戏里经常需要延时回调，例如“击败敌人 3 帧后到账奖励”或“拆除建筑 500 帧后退还一半造价”。Faux 不自动持久化普通逃逸闭包，因为匿名闭包可能隐式捕获难以序列化或随版本变化的局部状态。跨帧、跨存档的延迟行为用具名的 `action` 声明，用 `schedule` 预约执行（如上面的 `grant_reward`）。

`action` 是带有稳定行为标识和显式载荷的持久动作。它像普通函数一样可以被补丁拦截；写入存档时保存的是行为标识和参数载荷，而不是字节码或栈帧，卸载对应模组时也能按显式策略安全清理。

接下来读什么：[任务与挂起](tasks.md)。
