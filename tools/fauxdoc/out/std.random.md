# `std.random`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Rng`](#struct-rng)
  - [`Bag`](#struct-bag)
  - [`Dice`](#struct-dice)
- [函数](#section-fn)
  - [`rng`](#fn-rng)
  - [`Rng.next`](#fn-rng-next)
  - [`Rng.fork`](#fn-rng-fork)
  - [`Rng.below`](#fn-rng-below)
  - [`Rng.between`](#fn-rng-between)
  - [`Rng.unit`](#fn-rng-unit)
  - [`Rng.within`](#fn-rng-within)
  - [`Rng.chance`](#fn-rng-chance)
  - [`Rng.normal`](#fn-rng-normal)
  - [`Array.pick`](#fn-array-pick)
  - [`Array.weighted`](#fn-array-weighted)
  - [`Array.shuffle`](#fn-array-shuffle)
  - [`Array.sample`](#fn-array-sample)
  - [`bag`](#fn-bag)
  - [`Bag.draw`](#fn-bag-draw)
  - [`dice`](#fn-dice)
  - [`Rng.roll`](#fn-rng-roll)
  - [`Dice.lowest`](#fn-dice-lowest)
  - [`Dice.highest`](#fn-dice-highest)

<a id="section-struct"></a>
## 结构

<a id="struct-rng"></a>
### `struct` `Rng`

`seed` 定下是哪一串数，`drawn` 是已经取走了几个。

```fx
struct Rng
```

#### 字段 `seed`

- 类型：`i32`

```fx
seed: i32
```

#### 字段 `drawn`

- 类型：`i64` · 默认值：`0`

```fx
drawn: i64 = 0
```

<a id="struct-bag"></a>
### `struct` `Bag`

袋子：每种东西按数量放进去，抽一个少一个，抽空了再装满。长远看比例和 `weighted` 一样，
但不会连着倒霉，方块游戏发方块就用这个办法。

```fx
struct Bag
```

#### 字段 `counts`

- 类型：`[i32]`

```fx
counts: [i32]
```

#### 字段 `rest`

- 类型：`[i32]`

```fx
rest: [i32]
```

<a id="struct-dice"></a>
### `struct` `Dice`

掷 `count` 个 `sides` 面的骰子，留下最大的 `keep` 个，加起来再加 `bonus`。

```fx
struct Dice
```

#### 字段 `count`

- 类型：`i32`

```fx
count: i32
```

#### 字段 `sides`

- 类型：`i32`

```fx
sides: i32
```

#### 字段 `keep`

- 类型：`i32`

```fx
keep: i32
```

#### 字段 `bonus`

- 类型：`i32` · 默认值：`0`

```fx
bonus: i32 = 0
```

<a id="section-fn"></a>
## 函数

<a id="fn-rng"></a>
### `fn` `rng`

```fx
fn rng(seed: i32) -> Rng
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |

- 返回：[`Rng`](#struct-rng)

<a id="fn-rng-next"></a>
### `fn` `Rng.next`

下一个 32 位的数。其余的都从它来，给它打补丁就能改变所有的随机。

```fx
fn Rng.next(self: inout Rng) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |

- 返回：`i64`

<a id="fn-rng-fork"></a>
### `fn` `Rng.fork`

分出一个互不相干的 `Rng`，不影响自己接下来的数。同一个 `label` 总是分出同一个。

```fx
fn Rng.fork(self: ref Rng, label: Text) -> Rng
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Rng`](#struct-rng) | — |
| `label` | 值 | `Text` | — |

- 返回：[`Rng`](#struct-rng)

<a id="fn-rng-below"></a>
### `fn` `Rng.below`

`0..n` 里的一个整数；`n` 不是正数时得 0。

```fx
fn Rng.below(self: inout Rng, n: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |
| `n` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-rng-between"></a>
### `fn` `Rng.between`

`low` 到 `high` 之间的一个整数，两头都可能取到；`high` 比 `low` 小时得 `low`。

```fx
fn Rng.between(self: inout Rng, low: i32, high: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |
| `low` | 值 | `i32` | — |
| `high` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-rng-unit"></a>
### `fn` `Rng.unit`

`[0, 1)` 里的一个小数。

```fx
fn Rng.unit(self: inout Rng) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |

- 返回：`fix`

<a id="fn-rng-within"></a>
### `fn` `Rng.within`

`[low, high)` 里的一个小数。

```fx
fn Rng.within(self: inout Rng, low: fix, high: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |
| `low` | 值 | `fix` | — |
| `high` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-rng-chance"></a>
### `fn` `Rng.chance`

有 `share`（0 到 1）的可能是 `true`。

```fx
fn Rng.chance(self: inout Rng, share: fix) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |
| `share` | 值 | `fix` | — |

- 返回：`bool`

<a id="fn-rng-normal"></a>
### `fn` `Rng.normal`

正态分布：大多数离 `middle` 不远，约三分之二在 `spread` 以内，偶尔有很远的。身高、伤害、误差都像这样。

```fx
fn Rng.normal(self: inout Rng, middle: fix, spread: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |
| `middle` | 值 | `fix` | — |
| `spread` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-array-pick"></a>
### `fn` `Array.pick`

随便挑一个；空数组没有可挑的。

```fx
fn Array.pick<T>(self: ref [T], r: inout Rng) -> T?
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `r` | `inout` | [`Rng`](#struct-rng) | — |

- 返回：`T?`

<a id="fn-array-weighted"></a>
### `fn` `Array.weighted`

把数组里的数当作份量挑一个，返回下标：`[70, 25, 5].weighted(&r)` 有七成是 0。份量不是正数的挑不到；全都挑不到时是 `none`。

```fx
fn Array.weighted(self: ref [i32], r: inout Rng) -> i32?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[i32]` | — |
| `r` | `inout` | [`Rng`](#struct-rng) | — |

- 返回：`i32?`

<a id="fn-array-shuffle"></a>
### `fn` `Array.shuffle`

洗牌。每一种次序的可能都一样。

```fx
fn Array.shuffle<T>(self: inout [T], r: inout Rng)
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `r` | `inout` | [`Rng`](#struct-rng) | — |

<a id="fn-array-sample"></a>
### `fn` `Array.sample`

不重复地挑 `count` 个，不够就全要。挑出来的次序也是随机的。

```fx
fn Array.sample<T>(self: ref [T], r: inout Rng, count: i32) -> [T]
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `r` | `inout` | [`Rng`](#struct-rng) | — |
| `count` | 值 | `i32` | — |

- 返回：`[T]`

<a id="fn-bag"></a>
### `fn` `bag`

`counts[i]` 是第 `i` 种放几个：`bag([4, 2, 1])`。

```fx
fn bag(counts: [i32]) -> Bag
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `counts` | 值 | `[i32]` | — |

- 返回：[`Bag`](#struct-bag)

<a id="fn-bag-draw"></a>
### `fn` `Bag.draw`

抽一个，返回是第几种；袋子里什么也没放过时是 `none`。

```fx
fn Bag.draw(self: inout Bag, r: inout Rng) -> i32?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Bag`](#struct-bag) | — |
| `r` | `inout` | [`Rng`](#struct-rng) | — |

- 返回：`i32?`

<a id="fn-dice"></a>
### `fn` `dice`

读骰子的写法：`"d20"`、`"3d6+2"`、`"4d6k3"`（掷四个留三个大的）、`"2d8-1"`。写得不对就是 `none`。

```fx
fn dice(text: Text) -> Dice?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |

- 返回：[`Dice`](#struct-dice)`?`

<a id="fn-rng-roll"></a>
### `fn` `Rng.roll`

```fx
fn Rng.roll(self: inout Rng, dice: Dice) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Rng`](#struct-rng) | — |
| `dice` | 值 | [`Dice`](#struct-dice) | — |

- 返回：`i32`

<a id="fn-dice-lowest"></a>
### `fn` `Dice.lowest`

最少和最多能掷出多少。

```fx
fn Dice.lowest(self: Dice) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Dice`](#struct-dice) | — |

- 返回：`i32`

<a id="fn-dice-highest"></a>
### `fn` `Dice.highest`

```fx
fn Dice.highest(self: Dice) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Dice`](#struct-dice) | — |

- 返回：`i32`
