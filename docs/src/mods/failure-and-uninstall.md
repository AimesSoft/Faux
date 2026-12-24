# 故障与卸载迁移

本页说明模组在运行期出错或死循环时会发生什么，以及玩家在中途卸载模组后，存档里的扩展字段、枚举变体与挂起任务如何安全处理。

## 模组出错：整帧回滚与停机

先看一个极小的本体模块 `game.arena`：开局生成两名角色，每帧递增计时器，到第 3 帧把场上所有角色标记为非活跃：

```fx
module game.arena : sim
use std.game.*

struct Fighter { hp: i32, active: bool }
impl Component for Fighter {}
struct ClockState { tick: i32 }
var clock: ClockState = default

phase logic
phase settle after logic

system freeze_on_tick_3 in logic {
    clock.tick += 1
    if clock.tick == 3 {
        for (_, f) in query1::<&Fighter>() {
            f.active = false
        }
    }
}

fn setup() {
    let _ = spawn(Fighter { hp: 20, active: true })
    let _ = spawn(Fighter { hp: 40, active: true })
}
```

现在挂入一个带有缺陷的统计模组 `bad_stats`，它在 `settle` 阶段用总血量除以活跃人数，却忘记检查 `active == 0`：

```fx
module bad_stats : sim
use std.game.*
use game.arena.{Fighter, settle}

struct StatsState { avg_hp: i32 }
var stats: StatsState = default

system calc_avg in settle {
    var active = 0
    var total = 0
    for (_, f) in query1::<Fighter>() {
        total += f.hp
        if f.active { active += 1 }
    }
    stats.avg_hp = total / active
}
```

第 0 帧和第 1 帧一切正常；到了第 2 帧，`freeze_on_tick_3` 先把所有角色的 `active` 设为 `false`，随后 `bad_stats.calc_avg` 执行 `total / active` 触发整数除零。运行 `fauxc run` 会在第 2 帧停下并报告：

```text
第 2 帧出了故障：整数除以零
    在 bad_stats.fx:15:26（函数 bad_stats.calc_avg，模块 bad_stats，模组）
    这一帧没有提交，状态停在帧首。
运行到第 2 帧
```

发生模拟域故障时，运行器固定执行三步：

1. 整帧回滚：本帧里在 `settle` 之前已经运行完的 `freeze_on_tick_3` 对 `clock.tick` 和 `Fighter.active` 所做的全部修改一并撤销，会话退回第 2 帧帧首检查点。
2. 停机并记录证据：会话停在故障状态，向外壳交出故障记录（含帧号、出错文件与行列、函数名、模块名、是否属于模组以及故障原因）。
3. 显式决策而非静默自愈：运行时不自动重试（确定性必现错误重跑仍停在同一处），不自动停用出错模组（故障点所在包未必是根因），也不原地跳过这句除法。外壳向用户提供明确选择，例如原样重试、停用模组重新开局，或在恢复流程中调整状态与迁移存档。

## 模组诱发死循环时

燃料按固定事件表计量：每次调用（含 `next`）、每次启动任务（`start`）、每次循环回头、每次生成实体（`spawn`）各计 1 个单位，分两种模式：

- 局部模式（单机默认）：计量模组的代码、从模组代码里调出去的调用以及模组启动的任务。若模组在自己范围内死循环，燃料不够付时那一件事不发生，立即触发燃料耗尽故障并回滚整帧；此外外壳对整帧设有一个不分谁的总上限，超过就放弃这一帧并退回帧首。
- 全帧模式（锁步联机与公开服）：只要装有任意模组，整帧模拟共享同一个帧燃料账户，连带被间接诱发的宿主死循环也会在各端同一个事件前确定性耗尽停机。

## 卸载模组后的存档迁移

清理和回退策略在模组声明时就确定下来，并随存档保存，因此卸载模组后不需要原模组的代码仍在场：

| 模组留下的内容 | 卸载后的处理 |
| :--- | :--- |
| 扩展的结构或组件字段（如 `Hero.shield`） | 按声明策略处理，默认丢弃 |
| 新增的枚举变体（如 `State.Guard(amount)`） | 按声明时附带的纯转换 `else` 回退改写为旧变体（如 `State.Idle`） |
| 停在模组注入挂起点上的任务（如 `yield #channel`） | 按启动时的原始参数从任务根（如 `behave`）重新开始；若任务根本身属于已卸载的模组，则取消该任务 |
| 模组新增的内容编号（`Id<T>`）与持久动作（`action`） | 编号按符号表重映射；缺失条目与缺失动作按声明的迁移或缺失策略处理 |

接下来读什么：[权限边界](permissions.md)。
