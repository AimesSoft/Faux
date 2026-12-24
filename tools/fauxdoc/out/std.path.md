# `std.path`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`flood`](#fn-flood)
  - [`reach`](#fn-reach)
  - [`downhill`](#fn-downhill)
  - [`regions`](#fn-regions)
  - [`find_path`](#fn-find_path)
  - [`trail`](#fn-trail)
  - [`sight`](#fn-sight)
  - [`scan`](#fn-scan)
  - [`round_up`](#fn-round_up)
  - [`round_down`](#fn-round_down)
  - [`half_floor`](#fn-half_floor)

<a id="section-fn"></a>
## 函数

<a id="fn-flood"></a>
### `fn` `flood`

从 `from` 出发走到每一格最少要几步，走不到的是 -1。只能横竖走。

一次算出来，能回答很多问题：哪里连得通，最远的角落在哪，整群敌人各自往哪边追（见 `downhill`）。

```fx
fn flood(area: Area, open: ref [bool], from: i32) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `open` | `ref` | `[bool]` | — |
| `from` | 值 | `i32` | — |

- 返回：`[i32]`

<a id="fn-reach"></a>
### `fn` `reach`

```fx
fn reach(steps: inout [i32], queue: inout [i32], open: ref [bool], to: i32, count: i32)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `steps` | `inout` | `[i32]` | — |
| `queue` | `inout` | `[i32]` | — |
| `open` | `ref` | `[bool]` | — |
| `to` | 值 | `i32` | — |
| `count` | 值 | `i32` | — |

<a id="fn-downhill"></a>
### `fn` `downhill`

顺着 `flood` 的结果往回走一步，离出发点更近；已经到了或者走不到时原地不动。

```fx
fn downhill(area: Area, steps: ref [i32], from: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `steps` | `ref` | `[i32]` | — |
| `from` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-regions"></a>
### `fn` `regions`

给连成一片的格子编号，从 0 开始，不能走的是 -1。编号按每片最靠前的格子排。

```fx
fn regions(area: Area, open: ref [bool]) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `open` | `ref` | `[bool]` | — |

- 返回：`[i32]`

<a id="fn-find_path"></a>
### `fn` `find_path`

总花费最小的路，从 `from` 到 `to`，两头都在里面；没有路时是空的。只能横竖走。
`cost[i]` 是走进第 `i` 格的花费，至少是 1；0 或负数表示不能走。

```fx
fn find_path(area: Area, cost: ref [i32], from: i32, to: i32) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `cost` | `ref` | `[i32]` | — |
| `from` | 值 | `i32` | — |
| `to` | 值 | `i32` | — |

- 返回：`[i32]`

<a id="fn-trail"></a>
### `fn` `trail`

```fx
fn trail(came: ref [i32], to: i32) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `came` | `ref` | `[i32]` | — |
| `to` | 值 | `i32` | — |

- 返回：`[i32]`

<a id="fn-sight"></a>
### `fn` `sight`

站在 `from` 能看到哪些格子，最远看 `radius` 格。挡住视线的格子自己看得到，它后面的看不到。

看得到是相互的：空地上的甲看得到空地上的乙，乙就看得到甲。

```fx
fn sight(area: Area, clear: ref [bool], from: i32, radius: i32) -> [bool]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `clear` | `ref` | `[bool]` | — |
| `from` | 值 | `i32` | — |
| `radius` | 值 | `i32` | — |

- 返回：`[bool]`

<a id="fn-scan"></a>
### `fn` `scan`

在一个方向的四分之一圆里一行行往外看。`low`、`high` 是还没被挡住的斜率范围，写成分数 `x / y`。

```fx
fn scan(area: Area, clear: ref [bool], seen: inout [bool], eye: Int2, side: i32, radius: i32,
    first: i32, low: Int2, high: Int2)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `clear` | `ref` | `[bool]` | — |
| `seen` | `inout` | `[bool]` | — |
| `eye` | 值 | [`Int2`](std.vec.md#struct-int2) | — |
| `side` | 值 | `i32` | — |
| `radius` | 值 | `i32` | — |
| `first` | 值 | `i32` | — |
| `low` | 值 | [`Int2`](std.vec.md#struct-int2) | — |
| `high` | 值 | [`Int2`](std.vec.md#struct-int2) | — |

<a id="fn-round_up"></a>
### `fn` `round_up`

`depth * slope` 取最近的整数，恰好一半时分别往上和往下取。

```fx
fn round_up(depth: i32, slope: Int2) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `depth` | 值 | `i32` | — |
| `slope` | 值 | [`Int2`](std.vec.md#struct-int2) | — |

- 返回：`i32`

<a id="fn-round_down"></a>
### `fn` `round_down`

```fx
fn round_down(depth: i32, slope: Int2) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `depth` | 值 | `i32` | — |
| `slope` | 值 | [`Int2`](std.vec.md#struct-int2) | — |

- 返回：`i32`

<a id="fn-half_floor"></a>
### `fn` `half_floor`

```fx
fn half_floor(above: i32, below: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `above` | 值 | `i32` | — |
| `below` | 值 | `i32` | — |

- 返回：`i32`
