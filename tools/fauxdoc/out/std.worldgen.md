# `std.worldgen`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`cave`](#fn-cave)
  - [`smooth_cave`](#fn-smooth_cave)
  - [`keep_largest`](#fn-keep_largest)
  - [`maze`](#fn-maze)
  - [`scatter`](#fn-scatter)
  - [`place_point`](#fn-place_point)
  - [`has_room`](#fn-has_room)
  - [`island`](#fn-island)

<a id="section-fn"></a>
## 函数

<a id="fn-cave"></a>
### `fn` `cave`

细胞自动机的洞穴，`true` 是空地。先随机撒石头，再让每一格随大流几遍，碎石就聚成了洞壁。
`rock` 是一开始石头的比例，0.45 左右最像洞穴；边界总是石头。

```fx
fn cave(seed: i32, area: Area, rock: fix) -> [bool]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `rock` | 值 | `fix` | — |

- 返回：`[bool]`

<a id="fn-smooth_cave"></a>
### `fn` `smooth_cave`

周围八格连同自己，石头占到五格以上的变成石头，否则变成空地。给它打补丁就能换一种洞穴。

```fx
fn smooth_cave(area: Area, open: ref [bool]) -> [bool]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `open` | `ref` | `[bool]` | — |

- 返回：`[bool]`

<a id="fn-keep_largest"></a>
### `fn` `keep_largest`

只留下最大的一片空地，别的填死，保证哪里都走得到。

```fx
fn keep_largest(area: Area, open: ref [bool]) -> [bool]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `open` | `ref` | `[bool]` | — |

- 返回：`[bool]`

<a id="fn-maze"></a>
### `fn` `maze`

迷宫，`true` 是路。任意两处之间恰好有一条路。`area` 的宽和高应当是奇数，路在奇数行列上。

```fx
fn maze(seed: i32, area: Area) -> [bool]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |

- 返回：`[bool]`

<a id="fn-scatter"></a>
### `fn` `scatter`

把点匀称地撒在 `width` 乘 `height` 的地上，两两至少隔 `gap`，又几乎没有还能再放的空当。
种树、放石头、摆村庄用它，比纯随机自然得多。

```fx
fn scatter(seed: i32, width: fix, height: fix, gap: fix) -> [Vec2]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `width` | 值 | `fix` | — |
| `height` | 值 | `fix` | — |
| `gap` | 值 | `fix` | — |

- 返回：`[`[`Vec2`](std.vec.md#struct-vec2)`]`

<a id="fn-place_point"></a>
### `fn` `place_point`

```fx
fn place_point(area: Area, taken: inout [i32], points: inout [Vec2], active: inout [i32], cell: fix, at: Vec2)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `taken` | `inout` | `[i32]` | — |
| `points` | `inout` | `[`[`Vec2`](std.vec.md#struct-vec2)`]` | — |
| `active` | `inout` | `[i32]` | — |
| `cell` | 值 | `fix` | — |
| `at` | 值 | [`Vec2`](std.vec.md#struct-vec2) | — |

<a id="fn-has_room"></a>
### `fn` `has_room`

```fx
fn has_room(area: Area, taken: ref [i32], points: ref [Vec2], cell: fix, gap: fix, at: Vec2) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `taken` | `ref` | `[i32]` | — |
| `points` | `ref` | `[`[`Vec2`](std.vec.md#struct-vec2)`]` | — |
| `cell` | 值 | `fix` | — |
| `gap` | 值 | `fix` | — |
| `at` | 值 | [`Vec2`](std.vec.md#struct-vec2) | — |

- 返回：`bool`

<a id="fn-island"></a>
### `fn` `island`

岛屿的高度，在 `[-1, 1]` 里，0 是海面：中间高，四周慢慢沉进海里，海岸由噪声弄得弯弯曲曲。

```fx
fn island(seed: i32, area: Area) -> [fix]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |

- 返回：`[fix]`
