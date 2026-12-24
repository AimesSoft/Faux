# `std.motion`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Tween`](#struct-tween)
  - [`Spring`](#struct-spring)
  - [`Cooldown`](#struct-cooldown)
  - [`Beat`](#struct-beat)
- [枚举](#section-enum)
  - [`Ease`](#enum-ease)
- [函数](#section-fn)
  - [`ease_in`](#fn-ease_in)
  - [`ease_out`](#fn-ease_out)
  - [`ease_in_out`](#fn-ease_in_out)
  - [`bounce`](#fn-bounce)
  - [`tween`](#fn-tween)
  - [`Tween.step`](#fn-tween-step)
  - [`Tween.value`](#fn-tween-value)
  - [`Tween.is_done`](#fn-tween-is_done)
  - [`spring`](#fn-spring)
  - [`Spring.step`](#fn-spring-step)
  - [`Spring.kick`](#fn-spring-kick)
  - [`chase`](#fn-chase)
  - [`cooldown`](#fn-cooldown)
  - [`Cooldown.tick`](#fn-cooldown-tick)
  - [`Cooldown.is_ready`](#fn-cooldown-is_ready)
  - [`Cooldown.use_up`](#fn-cooldown-use_up)
  - [`beat`](#fn-beat)
  - [`Beat.tick`](#fn-beat-tick)

<a id="section-struct"></a>
## 结构

<a id="struct-tween"></a>
### `struct` `Tween`

```fx
struct Tween
```

#### 字段 `from`

- 类型：`fix`

```fx
from: fix
```

#### 字段 `to`

- 类型：`fix`

```fx
to: fix
```

#### 字段 `length`

- 类型：`fix`

```fx
length: fix
```

#### 字段 `kind`

- 类型：[`Ease`](#enum-ease)

```fx
kind: Ease
```

#### 字段 `age`

- 类型：`fix` · 默认值：`0.0`

```fx
age: fix = 0.0
```

<a id="struct-spring"></a>
### `struct` `Spring`

`tempo` 是每单位时间晃几个来回，越大越急；`damping` 是阻尼，1 正好不晃过头，0.3 左右会晃几下。

```fx
struct Spring
```

#### 字段 `value`

- 类型：`fix`

```fx
value: fix
```

#### 字段 `target`

- 类型：`fix`

```fx
target: fix
```

#### 字段 `speed`

- 类型：`fix` · 默认值：`0.0`

```fx
speed: fix = 0.0
```

#### 字段 `tempo`

- 类型：`fix`

```fx
tempo: fix
```

#### 字段 `damping`

- 类型：`fix`

```fx
damping: fix
```

<a id="struct-cooldown"></a>
### `struct` `Cooldown`

冷却：用过之后要等 `length` 才能再用。

```fx
struct Cooldown
```

#### 字段 `length`

- 类型：`i32`

```fx
length: i32
```

#### 字段 `left`

- 类型：`i32` · 默认值：`0`

```fx
left: i32 = 0
```

<a id="struct-beat"></a>
### `struct` `Beat`

节拍：每 `every` 次响一次。

```fx
struct Beat
```

#### 字段 `every`

- 类型：`i32`

```fx
every: i32
```

#### 字段 `at`

- 类型：`i32` · 默认值：`0`

```fx
at: i32 = 0
```

<a id="section-enum"></a>
## 枚举

<a id="enum-ease"></a>
### `enum` `Ease`

曲线的脾气。`Back` 会先退一点，`Elastic` 像橡皮筋，`Bounce` 像落地的球。

```fx
enum Ease
```

#### 变体 `Linear`

```fx
Linear
```

#### 变体 `Quad`

```fx
Quad
```

#### 变体 `Cubic`

```fx
Cubic
```

#### 变体 `Sine`

```fx
Sine
```

#### 变体 `Expo`

```fx
Expo
```

#### 变体 `Back`

```fx
Back
```

#### 变体 `Elastic`

```fx
Elastic
```

#### 变体 `Bounce`

```fx
Bounce
```

<a id="section-fn"></a>
## 函数

<a id="fn-ease_in"></a>
### `fn` `ease_in`

慢慢起步。`t` 超出 0 到 1 时按两端算。

```fx
fn ease_in(kind: Ease, t: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `kind` | 值 | [`Ease`](#enum-ease) | — |
| `t` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-ease_out"></a>
### `fn` `ease_out`

慢慢停下，是 `ease_in` 倒过来。界面上的东西多半该用这个。

```fx
fn ease_out(kind: Ease, t: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `kind` | 值 | [`Ease`](#enum-ease) | — |
| `t` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-ease_in_out"></a>
### `fn` `ease_in_out`

两头慢，中间快。

```fx
fn ease_in_out(kind: Ease, t: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `kind` | 值 | [`Ease`](#enum-ease) | — |
| `t` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-bounce"></a>
### `fn` `bounce`

球落地后的弹跳：四段抛物线，一段比一段矮。

```fx
fn bounce(t: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `t` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-tween"></a>
### `fn` `tween`

```fx
fn tween(from: fix, to: fix, length: fix, kind: Ease) -> Tween
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `from` | 值 | `fix` | — |
| `to` | 值 | `fix` | — |
| `length` | 值 | `fix` | — |
| `kind` | 值 | [`Ease`](#enum-ease) | — |

- 返回：[`Tween`](#struct-tween)

<a id="fn-tween-step"></a>
### `fn` `Tween.step`

过去 `time`，返回现在的数。到了终点就停在那里。

```fx
fn Tween.step(self: inout Tween, time: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Tween`](#struct-tween) | — |
| `time` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-tween-value"></a>
### `fn` `Tween.value`

```fx
fn Tween.value(self: ref Tween) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Tween`](#struct-tween) | — |

- 返回：`fix`

<a id="fn-tween-is_done"></a>
### `fn` `Tween.is_done`

```fx
fn Tween.is_done(self: ref Tween) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Tween`](#struct-tween) | — |

- 返回：`bool`

<a id="fn-spring"></a>
### `fn` `spring`

```fx
fn spring(value: fix, tempo: fix, damping: fix) -> Spring
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `value` | 值 | `fix` | — |
| `tempo` | 值 | `fix` | — |
| `damping` | 值 | `fix` | — |

- 返回：[`Spring`](#struct-spring)

<a id="fn-spring-step"></a>
### `fn` `Spring.step`

过去 `time`，返回新的位置。用的是隐式的算法，步子再大也不会越晃越厉害。

```fx
fn Spring.step(self: inout Spring, time: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Spring`](#struct-spring) | — |
| `time` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-spring-kick"></a>
### `fn` `Spring.kick`

推一把。

```fx
fn Spring.kick(self: inout Spring, speed: fix)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Spring`](#struct-spring) | — |
| `speed` | 值 | `fix` | — |

<a id="fn-chase"></a>
### `fn` `chase`

追着目标走，每过 `half_life` 距离减半。和帧率无关，分成几小步走和一大步走结果一样。

```fx
fn chase(x: fix, target: fix, half_life: fix, time: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |
| `target` | 值 | `fix` | — |
| `half_life` | 值 | `fix` | — |
| `time` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-cooldown"></a>
### `fn` `cooldown`

```fx
fn cooldown(length: i32) -> Cooldown
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `length` | 值 | `i32` | — |

- 返回：[`Cooldown`](#struct-cooldown)

<a id="fn-cooldown-tick"></a>
### `fn` `Cooldown.tick`

每帧调用一次。

```fx
fn Cooldown.tick(self: inout Cooldown)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Cooldown`](#struct-cooldown) | — |

<a id="fn-cooldown-is_ready"></a>
### `fn` `Cooldown.is_ready`

```fx
fn Cooldown.is_ready(self: Cooldown) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Cooldown`](#struct-cooldown) | — |

- 返回：`bool`

<a id="fn-cooldown-use_up"></a>
### `fn` `Cooldown.use_up`

能用就用掉，返回这次有没有用成。

```fx
fn Cooldown.use_up(self: inout Cooldown) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Cooldown`](#struct-cooldown) | — |

- 返回：`bool`

<a id="fn-beat"></a>
### `fn` `beat`

```fx
fn beat(every: i32) -> Beat
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `every` | 值 | `i32` | — |

- 返回：[`Beat`](#struct-beat)

<a id="fn-beat-tick"></a>
### `fn` `Beat.tick`

每帧调用一次，轮到的那一帧返回 `true`。

```fx
fn Beat.tick(self: inout Beat) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Beat`](#struct-beat) | — |

- 返回：`bool`
