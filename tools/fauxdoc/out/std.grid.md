# `std.grid`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Area`](#struct-area)
- [函数](#section-fn)
  - [`Area.count`](#fn-area-count)
  - [`Area.has`](#fn-area-has)
  - [`Area.index`](#fn-area-index)
  - [`Area.at`](#fn-area-at)
  - [`four_ways`](#fn-four_ways)
  - [`eight_ways`](#fn-eight_ways)
  - [`Area.near`](#fn-area-near)
  - [`line`](#fn-line)

<a id="section-struct"></a>
## 结构

<a id="struct-area"></a>
### `struct` `Area`

```fx
struct Area
```

#### 字段 `w`

- 类型：`i32`

```fx
w: i32
```

#### 字段 `h`

- 类型：`i32`

```fx
h: i32
```

<a id="section-fn"></a>
## 函数

<a id="fn-area-count"></a>
### `fn` `Area.count`

共有几格。

```fx
fn Area.count(self: Area) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Area`](#struct-area) | — |

- 返回：`i32`

<a id="fn-area-has"></a>
### `fn` `Area.has`

```fx
fn Area.has(self: Area, x: i32, y: i32) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Area`](#struct-area) | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |

- 返回：`bool`

<a id="fn-area-index"></a>
### `fn` `Area.index`

`(x, y)` 的下标。不检查有没有出界，出界的坐标会算到别的行去。

```fx
fn Area.index(self: Area, x: i32, y: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Area`](#struct-area) | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-area-at"></a>
### `fn` `Area.at`

下标对应的坐标。

```fx
fn Area.at(self: Area, index: i32) -> Int2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Area`](#struct-area) | — |
| `index` | 值 | `i32` | — |

- 返回：[`Int2`](std.vec.md#struct-int2)

<a id="fn-four_ways"></a>
### `fn` `four_ways`

上下左右四个方向，顺时针。

```fx
fn four_ways() -> [Int2]
```

- 返回：`[`[`Int2`](std.vec.md#struct-int2)`]`

<a id="fn-eight_ways"></a>
### `fn` `eight_ways`

加上斜的共八个方向，从正上方开始顺时针。

```fx
fn eight_ways() -> [Int2]
```

- 返回：`[`[`Int2`](std.vec.md#struct-int2)`]`

<a id="fn-area-near"></a>
### `fn` `Area.near`

`index` 往 `ways` 各走一步能到的格子的下标，走出界的不算。

```fx
fn Area.near(self: Area, index: i32, ways: ref [Int2]) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Area`](#struct-area) | — |
| `index` | 值 | `i32` | — |
| `ways` | `ref` | `[`[`Int2`](std.vec.md#struct-int2)`]` | — |

- 返回：`[i32]`

<a id="fn-line"></a>
### `fn` `line`

从 `from` 到 `to` 的一条直线经过的格子，两端都算。相邻两格可能是斜着挨着的。

```fx
fn line(from: Int2, to: Int2) -> [Int2]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `from` | 值 | [`Int2`](std.vec.md#struct-int2) | — |
| `to` | 值 | [`Int2`](std.vec.md#struct-int2) | — |

- 返回：`[`[`Int2`](std.vec.md#struct-int2)`]`
