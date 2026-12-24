# `std.math`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`div_floor`](#fn-div_floor)
  - [`div_ceil`](#fn-div_ceil)
  - [`wrap`](#fn-wrap)
  - [`sign`](#fn-sign)
  - [`gcd`](#fn-gcd)
  - [`power`](#fn-power)
  - [`root`](#fn-root)
  - [`ceil`](#fn-ceil)
  - [`round`](#fn-round)
  - [`fract`](#fn-fract)
  - [`cell_of`](#fn-cell_of)
  - [`lerp`](#fn-lerp)
  - [`unlerp`](#fn-unlerp)
  - [`unit`](#fn-unit)
  - [`smoothstep`](#fn-smoothstep)
  - [`approach`](#fn-approach)
  - [`ping_pong`](#fn-ping_pong)
  - [`sqrt`](#fn-sqrt)
  - [`pow`](#fn-pow)
  - [`exp2`](#fn-exp2)
  - [`log2`](#fn-log2)
  - [`angle_of`](#fn-angle_of)
  - [`turn_between`](#fn-turn_between)

<a id="section-fn"></a>
## 函数

<a id="fn-div_floor"></a>
### `fn` `div_floor`

向下取整的除法：`div_floor(-7, 2)` 是 -4。普通的 `/` 向零取整，在 0 两边会各占一格，格子坐标要用这个。

```fx
fn div_floor(a: i32, b: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `i32` | — |
| `b` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-div_ceil"></a>
### `fn` `div_ceil`

向上取整的除法：`div_ceil(7, 2)` 是 4。

```fx
fn div_ceil(a: i32, b: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `i32` | — |
| `b` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-wrap"></a>
### `fn` `wrap`

总落在 `0..n` 里的余数：`wrap(-1, 8)` 是 7。环形的地图和轮流的下标用它。`n` 应当是正数。

```fx
fn wrap(a: i32, n: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `i32` | — |
| `n` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-sign"></a>
### `fn` `sign`

-1、0 或 1。

```fx
fn sign(x: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-gcd"></a>
### `fn` `gcd`

最大公约数，不为负；`gcd(0, 0)` 是 0。

```fx
fn gcd(a: i32, b: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `i32` | — |
| `b` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-power"></a>
### `fn` `power`

整数的非负整数次方，放不下时报越界。

```fx
fn power(base: i64, times: i32) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `base` | 值 | `i64` | — |
| `times` | 值 | `i32` | — |

- 返回：`i64`

<a id="fn-root"></a>
### `fn` `root`

平方根的整数部分；负数得 0。

```fx
fn root(n: i64) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `n` | 值 | `i64` | — |

- 返回：`i64`

<a id="fn-ceil"></a>
### `fn` `ceil`

向上取整。

```fx
fn ceil(x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-round"></a>
### `fn` `round`

取最近的整数，恰好一半时远离零：2.5 得 3，-2.5 得 -3。

```fx
fn round(x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-fract"></a>
### `fn` `fract`

小数部分，总在 `[0, 1)` 里：`fract(-0.25)` 是 0.75。

```fx
fn fract(x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-cell_of"></a>
### `fn` `cell_of`

所在的整数格，也就是向下取整后的整数。`i32(x)` 是向零取整，在 0 两边不对称。

```fx
fn cell_of(x: fix) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`i32`

<a id="fn-lerp"></a>
### `fn` `lerp`

从 `a` 到 `b` 走 `t` 的比例，`t` 可以超出 0 到 1。

```fx
fn lerp(a: fix, b: fix, t: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `fix` | — |
| `b` | 值 | `fix` | — |
| `t` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-unlerp"></a>
### `fn` `unlerp`

`lerp` 的反面：`x` 在 `a` 到 `b` 的什么比例上。两端相同时得 0。

```fx
fn unlerp(a: fix, b: fix, x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `fix` | — |
| `b` | 值 | `fix` | — |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-unit"></a>
### `fn` `unit`

夹到 0 与 1 之间。

```fx
fn unit(x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-smoothstep"></a>
### `fn` `smoothstep`

0 到 1 之间平滑的过渡，两端的斜率是 0；`x` 不到 `low` 得 0，过了 `high` 得 1。

```fx
fn smoothstep(low: fix, high: fix, x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `low` | 值 | `fix` | — |
| `high` | 值 | `fix` | — |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-approach"></a>
### `fn` `approach`

朝 `target` 走一步，最多走 `step`，不会走过头。

```fx
fn approach(x: fix, target: fix, step: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |
| `target` | 值 | `fix` | — |
| `step` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-ping_pong"></a>
### `fn` `ping_pong`

在 0 与 `length` 之间来回：巡逻、呼吸灯。

```fx
fn ping_pong(x: fix, length: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |
| `length` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-sqrt"></a>
### `fn` `sqrt`

平方根，向下取到定点数的最后一格；负数得 0。

```fx
fn sqrt(x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-pow"></a>
### `fn` `pow`

整数次方，次数可以是负的。中途放不下时报越界。

```fx
fn pow(x: fix, times: i32) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |
| `times` | 值 | `i32` | — |

- 返回：`fix`

<a id="fn-exp2"></a>
### `fn` `exp2`

2 的 `x` 次方，相对误差不超过一亿分之一；`x` 达到 31 时报越界，很小时得 0。

```fx
fn exp2(x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-log2"></a>
### `fn` `log2`

以 2 为底的对数，误差不超过几格；`x` 不是正数时没有对数，返回最小的定点数。

```fx
fn log2(x: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-angle_of"></a>
### `fn` `angle_of`

从 x 轴正向转到方向 `(x, y)` 的角度，在 `(-0.5, 0.5]` 圈里；原点得 0。误差在百万分之一圈以内。

```fx
fn angle_of(x: fix, y: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-turn_between"></a>
### `fn` `turn_between`

从角 `from` 转到角 `to` 最近的转法，正的是逆时针，在 `[-0.5, 0.5)` 圈里。

```fx
fn turn_between(from: fix, to: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `from` | 值 | `fix` | — |
| `to` | 值 | `fix` | — |

- 返回：`fix`
