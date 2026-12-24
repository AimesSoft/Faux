# `std.noise`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Cellular`](#struct-cellular)
- [函数](#section-fn)
  - [`fade`](#fn-fade)
  - [`signed`](#fn-signed)
  - [`value2`](#fn-value2)
  - [`value3`](#fn-value3)
  - [`slope2`](#fn-slope2)
  - [`gradient2`](#fn-gradient2)
  - [`slope3`](#fn-slope3)
  - [`gradient3`](#fn-gradient3)
  - [`octave_seed`](#fn-octave_seed)
  - [`fractal2`](#fn-fractal2)
  - [`fractal3`](#fn-fractal3)
  - [`ridged2`](#fn-ridged2)
  - [`cellular2`](#fn-cellular2)

<a id="section-struct"></a>
## 结构

<a id="struct-cellular"></a>
### `struct` `Cellular`

`near`、`next` 是到最近和次近的点的距离；`id` 是最近那个点的散列，同一片里都相同。
`next - near` 接近 0 的地方是两片的交界。

```fx
struct Cellular
```

#### 字段 `near`

- 类型：`fix`

```fx
near: fix
```

#### 字段 `next`

- 类型：`fix`

```fx
next: fix
```

#### 字段 `id`

- 类型：`i64`

```fx
id: i64
```

<a id="section-fn"></a>
## 函数

<a id="fn-fade"></a>
### `fn` `fade`

0 到 1 的过渡，两端的斜率和弯曲都是 0，所以格子的接缝看不出来。

```fx
fn fade(t: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `t` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-signed"></a>
### `fn` `signed`

散列换成 `[-1, 1)` 里的小数。

```fx
fn signed(hashed: i64) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `hashed` | 值 | `i64` | — |

- 返回：`fix`

<a id="fn-value2"></a>
### `fn` `value2`

在 `[-1, 1)` 里。

```fx
fn value2(seed: i32, x: fix, y: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-value3"></a>
### `fn` `value3`

三维的值噪声。

```fx
fn value3(seed: i32, x: fix, y: fix, z: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |
| `z` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-slope2"></a>
### `fn` `slope2`

从格点出发走 `(x, y)`，沿这个格点的坡向升高了多少。坡向有八种，长度都一样。

```fx
fn slope2(hashed: i64, x: fix, y: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `hashed` | 值 | `i64` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-gradient2"></a>
### `fn` `gradient2`

在 `[-1, 1]` 里，大多数时候在 -0.6 到 0.6 之间。

```fx
fn gradient2(seed: i32, x: fix, y: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-slope3"></a>
### `fn` `slope3`

三维的坡向指向立方体十二条棱的中点。

```fx
fn slope3(hashed: i64, x: fix, y: fix, z: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `hashed` | 值 | `i64` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |
| `z` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-gradient3"></a>
### `fn` `gradient3`

在 `[-1, 1]` 里。洞穴、悬崖、浮空的石头都从它来。

```fx
fn gradient3(seed: i32, x: fix, y: fix, z: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |
| `z` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-octave_seed"></a>
### `fn` `octave_seed`

每一层各用一个种子，层与层之间才不会对齐。

```fx
fn octave_seed(seed: i32, octave: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `octave` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-fractal2"></a>
### `fn` `fractal2`

叠 `octaves` 层梯度噪声，结果仍在 `[-1, 1]` 里。

```fx
fn fractal2(seed: i32, x: fix, y: fix, octaves: i32) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |
| `octaves` | 值 | `i32` | — |

- 返回：`fix`

<a id="fn-fractal3"></a>
### `fn` `fractal3`

```fx
fn fractal3(seed: i32, x: fix, y: fix, z: fix, octaves: i32) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |
| `z` | 值 | `fix` | — |
| `octaves` | 值 | `i32` | — |

- 返回：`fix`

<a id="fn-ridged2"></a>
### `fn` `ridged2`

山脊：噪声穿过 0 的地方折成尖的，连成一道道山梁。在 `[0, 1]` 里，1 是山脊。

```fx
fn ridged2(seed: i32, x: fix, y: fix, octaves: i32) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |
| `octaves` | 值 | `i32` | — |

- 返回：`fix`

<a id="fn-cellular2"></a>
### `fn` `cellular2`

```fx
fn cellular2(seed: i32, x: fix, y: fix) -> Cellular
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |

- 返回：[`Cellular`](#struct-cellular)
