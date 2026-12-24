# 顺序与冲突

本页说明多个补丁同时落在同一节点上时如何叠成调用链、先后约束怎么写，以及顺序敏感组合与硬性加载冲突的区别。

## 同一节点上的叠加顺序

多个补丁命中同一个节点时，排序居前者处于外层——它先进入、后退出，并决定是否以及如何经 `next` 进入内层补丁。排序遵循三条规则：

1. 显式先后约束优先：在补丁体内用 `order before 目标`（排在目标外层，先于目标进入）或 `order after 目标`（排在目标内层，后于目标进入）指定相对次序。全语言所有的先后约束（系统、数据生成器、补丁）遵循同一条规则：不写 `optional` 时要求目标存在，否则加载报错；写成 `order after optional link_mod.split_damage` 时，目标所属模组未安装则忽略这条约束。在场约束成环属于加载错误。
2. 默认层序：未被显式约束定序的并列补丁按模组列表的顺序叠放，列表里靠前的模组在外层。
3. 层次固定：对于一次调用，从外到内的固定层次依次是：包住整个表达式的补丁（`at expr`） → 求实参 → 包住调用那一步的补丁（`at call`） → 被调函数边界上的补丁 → 函数体。排序约束只在同一层内部生效，不能颠倒各层关系。另外，向 `match` 添加的 `case` 分支固定排在原有分支之后。

## 顺序敏感案例：无敌盾与伤害分摊

并非所有互相影响的两个补丁都是错误。先看一个极小的本体模块 `game.combat`：

```fx
module game.combat : sim
use std.game.*

struct Health { hp: i32, invincible: bool }
impl Component for Health {}
struct Partner { other: Entity }
impl Component for Partner {}

fn damage(target: Entity, amount: i32) {
    guard alias health = target[Health]? else { return }
    health.hp = max(0, health.hp - amount)
}
```

现在两个模组都挂在 `damage` 的函数边界上——一个让无敌角色免疫伤害，另一个把一半伤害分摊给同伴：

```fx
// 模组一：处于无敌状态时直接返回，不调用 next
module shield_mod : sim
use game.combat.{Health, damage}

patch block_invincible on damage {
    around(target, amount) {
        if let health = target[Health]?, health.invincible { return }
        next(target, amount)
    }
}
```

```fx
// 模组二：有同伴时把一半伤害转给同伴，剩余一半交给下游
module link_mod : sim
use game.combat.{Partner, damage}

patch split_damage on damage {
    around(target, amount) {
        guard amount > 1, let link = target[Partner]? else { return next(target, amount) }
        let shared = amount / 2
        damage(link.other, shared)
        next(target, amount - shared)
    }
}
```

假设角色甲（20 血、无敌）与同伴乙（20 血、非无敌）绑定，现在对甲调用 `damage(a, 10)`。模组列表的先后顺序会产生不同的结果：

- `shield_mod` 排在前（`block_invincible` 在外层）：`block_invincible` 发现甲处于无敌状态后直接 `return`，根本不进入 `split_damage`。结果：甲和乙的血量都保持 `20`。
- `link_mod` 排在前（`split_damage` 在外层）：`split_damage` 先调用 `damage(b, 5)` 把 5 点伤害分给了乙，再把剩余 5 点经 `next` 交给 `block_invincible` 免除。结果：甲的血量保持 `20`，乙的血量降为 `15`。

这种双方各自合法、但结果随排序变化的组合称为顺序敏感组合。它们不会阻断加载，而是交由玩家或整合包作者决定排序；如果模组作者希望固定相对次序（例如让无敌始终先于伤害分摊生效），可以在补丁里加上显式约束：

```fx
patch block_invincible on damage {
    order before optional link_mod.split_damage
    around(target, amount) {
        if let health = target[Health]?, health.invincible { return }
        next(target, amount)
    }
}
```

## 哪些冲突会在加载期直接报错

与顺序敏感不同，以下类型层或结构层冲突不能靠模组列表顺序静默裁决，会在加载期直接拒绝并报告具体位置：

- 补丁、系统或数据生成器的在场先后约束形成环。
- 选择器未命中、命中数与预期不符、本体升级后迁移存在歧义，或捕获的宿主槽类型不匹配。
- 新增的 `case` 分支已被原有分支覆盖，或补丁与被包节点的签名、出口规则不符。
- 补丁注入的挂起传播到了标有 `nosuspend` 的同步外部边界。

接下来读什么：[注入挂起](suspending.md)。
