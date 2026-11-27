# 可交换的数值修改

本页介绍专用于数值平衡的四种可交换修改：`add`、`scale`、`at_least`、`at_most`，以及它们如何把多个模组的数值改动合成与加载顺序无关的一次计算。

## 为什么不直接用普通 `around` 改数值

如果模组甲把血量加 5，模组乙把血量乘 2，两者都写普通 `around` 或 `map`：

- 甲在外、乙在内时，先乘 2 再加 5：原值 12 变成 `12 * 2 + 5 = 29`。
- 乙在外、甲在内时，先加 5 再乘 2：原值 12 变成 `(12 + 5) * 2 = 34`。

更隐蔽的问题在于溢出检查：对 `i8` 最大值先加 1 再减 1，按普通整数运算会中途溢出报错，而先减 1 再加 1 却能通过。即使全是加法，普通补丁也不能凭直觉交换顺序。

## 本体与两个数值模组

先看一个极小的本体规则模块 `game.rules`，定义了刷怪间隔常量和按波次计算敌人血量的函数：

```fx
module game.rules : sim

const spawn_interval: i32 = 10

fn enemy_hp(wave: i32) -> i32 {
    #hp (10 + wave * 2)
}
```

现在两个彼此不知情的模组同时调整这些数值：

```fx
// 模组一：给每波敌人血量加 5
module tough_enemies : sim
use game.rules.enemy_hp

patch extra_hp on enemy_hp at expr #hp {
    add 5
}
```

```fx
// 模组二：缩短刷怪间隔上限，并把血量加 3 再翻倍
module hard_mode : sim
use game.rules.{spawn_interval, enemy_hp}

patch faster_waves on spawn_interval {
    at_most 4
}

patch scale_hp on enemy_hp at expr #hp {
    add 3
    scale 2
}
```

同一个补丁里可以写多条修改（如 `scale_hp` 同时写了 `add 3` 和 `scale 2`），也可以直接落在常量上（如 `faster_waves on spawn_interval`）。`add`、`scale`、`at_least`、`at_most` 后面的数值必须是常量表达式（字面量、常量的名字以及它们的算术运算），这样多个模组的合并结果才能保证与加载顺序无关。

## 合成规则

落在同一个节点上的全部可交换修改不会按模组顺序逐个求值，而是合并成一次固定次序的计算：

1. 将节点原值加上所有 `add` 的总和；
2. 乘以所有 `scale` 的乘积；
3. 与所有 `at_least` 中的最大值取较大者作为下限；
4. 与所有 `at_most` 中的最小值取较小者作为上限；
5. 中间过程按精确值计算，最后统一做一次目标整数类型的范围检查。

以上面的第 1 波敌人为例（原值 `10 + 1 * 2 = 12`），同时安装 `tough_enemies`（`add 5`）和 `hard_mode`（`add 3`、`scale 2`）：无论哪个模组排在前面，`enemy_hp(1)` 的结果始终是 `(12 + 5 + 3) * 2 = 40`，`spawn_interval` 始终为 `4`。对 `i8` 最大值同时施加 `add 1` 与 `add -1` 时，按精确值合并为 `+0`，最后检查范围通过，不会因顺序不同而中途溢出。

如果模组的数值改动无法表达为这四种形式（例如需要按实时血量或地图位置动态计算），再使用普通 `map` 或 `around`，并在需要时配合显式顺序约束（见下一页 [顺序与冲突](ordering-and-conflicts.md)）。

接下来读什么：[顺序与冲突](ordering-and-conflicts.md)。
