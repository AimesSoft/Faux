# 任务与挂起

本页介绍用于跨多帧持续行为的任务（`task`）、启动方式（`start`）以及挂起（`yield`）的精确语义。

## 声明与启动任务

需要跨越多个游戏帧的逻辑（如巡逻 AI、持续施法或引导动作）用 `task` 声明，在内部用 `yield` 暂停并让出控制权，外部用 `start` 启动。

下面是一个守卫来回巡逻的完整示例：

```fx
module game.tasks_ex : sim
use std.game.*

struct Patrol { pos: i32, dir: i32, limit: i32 }
impl Component for Patrol {}

fn step_patrol(p: inout Patrol) {
    p.pos += p.dir
    if p.pos >= p.limit or p.pos <= 0 {
        p.dir = -p.dir
    }
}

task patrol(id: Entity) {
    loop {
        guard alias p = id[Patrol]? else { return }
        step_patrol(&p)
        yield #step
    }
}

fn spawn_guard() {
    let id = spawn(Patrol { pos: 0, dir: 1, limit: 3 })
    start patrol(id)
}
```

和 `emit` 一样，`start` 新投递的任务先进入本段私有出箱，待本段正常结束或挂起后才按入队序发布；本帧新启动的任务排在已有就绪任务之后，也会在本帧走完它的第一段（不抢占当前执行段），而执行 `yield` 之后最早在下一帧继续。

## `yield` 保存什么、不保存什么

- `yield` 保存从当前挂起点一直到最近任务根的完整续体，包括程序点、调用栈、已经求值的操作数、正在执行的补丁与 `next` 层、活跃局部变量、逻辑位置及其存在见证、查询候选与游标，以及燃料计量归属。
- `yield` 不保存旧执行段的出箱，也不把旧帧事务冻结带到下一帧。挂起本身会结束当前执行段并发布本段出箱；恢复时，续体在当前帧的新执行段里从 `yield` 之后继续运行，不会重算挂起前的实参，也不会重复执行挂起前的写入。
- 无特别声明的 `yield` 最早在下一帧就绪，防止单个任务在同一帧内反复 `yield` 无限入队。
- 任务续体至多恢复一次，避免把持有不可复制资源的调用栈复制出两份。

## 具名挂起点与恢复后的位置重验

在 `yield` 后加一个稳定标签（如上面的 `yield #step`），可以在存档中明确标识这个挂起位置。

如果在挂起跨帧期间，任务之前借出的某个实体被销毁或组件被移除，恢复那一刻本身不会扫描所有位置并立刻报错；只有恢复之后的代码真正对该位置形成新投影、读取或写入时，才会触发位置失效故障。如果恢复后的代码不再使用那个位置，任务可以正常结束。因此，对跨帧期间可能消失的目标，推荐在恢复后用 `guard alias p = id[Patrol]? else { return }` 重新做可失败绑定。

即使一个普通函数原本不含 `yield`，模组也可以向其内部注入 `yield`，挂起会自动沿调用链传播到任务根。详见 [注入挂起](../mods/suspending.md)。

接下来读什么：[数据阶段](data-stages.md)。
