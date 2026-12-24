# 注入挂起

本页说明模组如何向一个原本同步的函数注入 `yield`，以及挂起效果如何沿调用链自动传播到任务根。

## 本体：同步行动函数与主循环任务

先看一个极小的本体模块 `game.actor`：角色的持续行为放在 `task behave` 里，而具体执行一步动作的是普通同步函数 `fn perform`（内部没有任何 `yield`）：

```fx
module game.actor : sim
use std.game.*

struct Hero { hp: i32, max_hp: i32 }
impl Component for Hero {}
enum Action { Idle, Heal }

fn perform(hero: inout Hero, action: Action) {
    match action {
        Action.Idle => {}
        Action.Heal => { hero.hp = min(hero.max_hp, hero.hp + 2) }
    }
}

fn pick_action(hero: ref Hero) -> Action {
    if hero.hp < hero.max_hp { Action.Heal } else { Action.Idle }
}

task behave(id: Entity) {
    loop {
        guard alias hero = id[Hero]? else { return }
        let action = pick_action(&hero)
        perform(&hero, action)
        yield
    }
}
```

## 向普通函数注入 `yield`

现在模组 `channel_mod` 新增一种需要连续 3 帧引导回复的动作 `Action.Channel(per_frame)`，并直接在原本同步的 `perform` 内部注入了带具名标签的 `yield #channel`：

```fx
module channel_mod : sim
use game.actor.{Hero, Action, perform, pick_action}

extend Action { Channel(i32) else Action.Idle }

patch prefer_channel on pick_action {
    map(action) {
        if action == Action.Heal { Action.Channel(3) } else { action }
    }
}

patch do_channel on perform at match Action {
    case Action.Channel(per_frame) {
        for _ in 0..3 {
            host.hero.hp = min(host.hero.max_hp, host.hero.hp + per_frame)
            yield #channel
        }
    }
}
```

如果一个 5 血的角色（上限 20）启动 `behave` 并推进 3 帧，每帧都会在 `do_channel` 循环内回复 3 点血并在 `yield #channel` 处暂停，3 帧后血量升至 `14`。

## 沿调用链自动升格

Faux 不要求宿主事先把可能被改写的函数改成异步签名。加载期织入完成后，系统会从 `perform` 内部新出现的 `yield #channel` 出发，沿调用图向上传播，自动把 `perform` 升格为可挂起形式，直到包裹它的任务根 `behave`：

- 挂起时保存的续体覆盖从 `yield #channel` 到 `behave` 的整条活跃调用栈，包括 `behave` 里尚未结束的循环帧和 `perform` 持有的 `hero: inout Hero` 逻辑位置。
- 下一帧恢复时，执行直接从 `yield #channel` 之后继续下一轮 `for` 循环，不会重进 `behave` 的循环头，也不会重新调用 `pick_action`。

## 跨帧期间实体消失怎么办

引导回复持续三帧，期间角色本身可能被别处销毁或移除了 `Hero` 组件：

- 恢复那一刻不会扫描调用栈里所有位置并立刻报错。
- 只有恢复后的代码真正对 `host.hero` 读写时，如果实体已销毁或组件已被移除，才会确定性触发位置失效故障。
- 如果模组需要容忍跨帧期间目标消失，可在循环里改为持有实体句柄 `Entity`，并在每帧恢复后用 `guard alias hero = id[Hero]? else { break }` 重新做可失败绑定（见 [位置与别名](../tour/places.md) 与 [任务与挂起](../game/tasks.md)）。

## 同步边界：`nosuspend`

如果某个外部驱动回调或引擎钩子在物理上要求当场同步返回，会标为 `nosuspend`（见 [函数与传递方式](../tour/functions.md)）。当补丁注入的 `yield` 沿调用链向上传播、触及一个 `nosuspend` 边界且没有异步外壳协议时，加载器应拒绝这个模组组合并报告从 `yield` 节点到该边界的调用路径。

关于卸载带具名挂起点模组后的存档处理，见 [故障与卸载迁移](failure-and-uninstall.md)。

接下来读什么：[表现域模组](view-mods.md)。
