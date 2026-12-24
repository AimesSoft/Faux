# 查询

本页介绍如何用 `std.game` 提供的 `query1`～`query4` 与 `pairs` 批量遍历实体组件，以及遍历期间发生实体增删或组件修改时的精确行为。

## 基础写法：`query1` 至 `query4`

`std.game` 按列数提供 `query1::<...>()`、`query2::<...>()`、`query3::<...>()` 和 `query4::<...>()` 四个查询入口，按组件组合筛选实体，可在 `for` 循环中迭代。结果的每一项是一个元组：第一项是实体句柄 `Entity`，后面依次对应各非排除列。

类型参数列表中可以混合四种写法：

| 写法 | 含义 |
| :--- | :--- |
| `C` | 实体必须拥有组件 `C`，循环体得到只读值 |
| `&C` | 实体必须拥有组件 `C`，循环体得到可写位置 |
| `C?` | 可选列，实体有无 `C` 均可匹配；绑定为 `C?`（取迭代到达该行时的组件值，未安装时为 `none`） |
| `not C` | 实体必须没有组件 `C`（计入 `queryN` 的列数，只做筛选，不产生元组项） |

下面的系统筛选出所有未中毒的实体，为它们恢复 1 点血量，并示范了带可选列的查询：

```fx
module game.queries_ex : sim
use std.game.*

struct Position { x: i32, y: i32 }
impl Component for Position {}
struct Health { hp: i32, max_hp: i32 }
impl Component for Health {}
struct Shield { bonus: i32 }
impl Component for Shield {}
struct Poisoned { damage: i32 }
impl Component for Poisoned {}

phase logic

system heal_unpoisoned in logic {
    for (_, health) in query2::<&Health, not Poisoned>() {
        health.hp = min(health.max_hp, health.hp + 1)
    }
}

system bonus_regen in logic after heal_unpoisoned {
    for (_, health, shield) in query2::<&Health, Shield?>() {
        if let s = shield {
            health.hp = min(health.max_hp, health.hp + s.bonus)
        }
    }
}
```

只需要实体句柄而不需要读组件字段时，可以把组件项写成 `_`，例如 `for (id, _) in query1::<Health>()`。

## 成对查询：`pairs(...)`

需要处理两个不同实体之间的交互（例如相邻角色平摊血量或两两碰撞）时，用 `pairs(queryN::<...>())` 遍历所有互异的实体对。因为每对的两个实体必然互异，同时把它们各自的可写组件传给 `inout` 参数不会触发重叠故障：

```fx
fn distance(a: Position, b: Position) -> i32 pure {
    abs(a.x - b.x) + abs(a.y - b.y)
}

fn balance_hp(a: inout Health, b: inout Health) {
    let diff = a.hp - b.hp
    if diff > 1 {
        a.hp -= diff / 2
        b.hp += diff / 2
    }
}

system share_health in logic after bonus_regen {
    for ((_, pos_a, hp_a), (_, pos_b, hp_b)) in pairs(query2::<Position, &Health>()) {
        if distance(pos_a, pos_b) == 1 {
            balance_hp(&hp_a, &hp_b)
        }
    }
}
```

## 冻结名单，但不冻结值

遍历实体期间，循环体或模组补丁可能会销毁别的实体或增删组件。查询遵循两条规则：

1. 打开查询时，按实体的出生顺序冻结候选名单，同时记录每个候选上必需组件的当前安装见证。遍历期间新生成或新满足条件的实体不会追加到本次查询中（但循环体内新开的嵌套查询可以看见它们）。
2. 迭代到达某一个候选项时再做一次门禁检查：仅当该实体依然存活、所有必需组件仍保持打开时的那次安装（没有被移除再重装）、且所有 `not C` 排除条件当下依然成立时，才进入循环体，读到的是该组件此刻的最新值，可选列 `C?` 也在此刻取值；否则跳过这一项。

入项之后，循环体里拿到的 `&C` 就是组件本身的位置，不是循环末尾写回的副本：如果循环体中途被补丁移除了组件，下一次强制读写同样触发位置失效故障。

接下来读什么：[系统与阶段](systems-and-phases.md)。
