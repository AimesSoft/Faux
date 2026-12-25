# `std.rig`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Place`](#struct-place)
  - [`Bent`](#struct-bent)
- [函数](#section-fn)
  - [`place`](#fn-place)
  - [`turned`](#fn-turned)
  - [`Place.turn`](#fn-place-turn)
  - [`Place.put`](#fn-place-put)
  - [`Place.after`](#fn-place-after)
  - [`Place.undo`](#fn-place-undo)
  - [`Place.pinned`](#fn-place-pinned)
  - [`facing_along`](#fn-facing_along)
  - [`swing`](#fn-swing)
  - [`shortest_arc`](#fn-shortest_arc)
  - [`Place.blend`](#fn-place-blend)
  - [`reach`](#fn-reach)
  - [`limb`](#fn-limb)
  - [`Array.matrices`](#fn-array-matrices)

<a id="section-struct"></a>
## 结构

<a id="struct-place"></a>
### `struct` `Place`

一个朝向加一个位置。`x`、`y`、`z` 是转过之后的三个轴，互相垂直、长度都是 1。
用来搬骨头时，它把绑定姿势下的点搬到现在该在的地方。

```fx
struct Place
```

#### 字段 `x`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
x: Vec3
```

#### 字段 `y`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
y: Vec3
```

#### 字段 `z`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
z: Vec3
```

#### 字段 `at`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
at: Vec3
```

<a id="struct-bent"></a>
### `struct` `Bent`

两节的肢体弯成什么样：中间关节在哪，末端够到了哪。

```fx
struct Bent
```

#### 字段 `middle`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
middle: Vec3
```

#### 字段 `tip`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
tip: Vec3
```

<a id="section-fn"></a>
## 函数

<a id="fn-place"></a>
### `fn` `place`

在 `at`，不转。

```fx
fn place(at: Vec3) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `at` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-turned"></a>
### `fn` `turned`

在原点，先向右歪 `roll`，再向前俯 `pitch`，最后向左转 `yaw`。

```fx
fn turned(yaw: fix, pitch: fix = 0.0, roll: fix = 0.0) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `yaw` | 值 | `fix` | — |
| `pitch` | 值 | `fix` | `0.0` |
| `roll` | 值 | `fix` | `0.0` |

- 返回：[`Place`](#struct-place)

<a id="fn-place-turn"></a>
### `fn` `Place.turn`

只转方向，不搬位置。

```fx
fn Place.turn(self: Place, v: Vec3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Place`](#struct-place) | — |
| `v` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Vec3`](std.vec.md#struct-vec3)

<a id="fn-place-put"></a>
### `fn` `Place.put`

把一个点搬过去。

```fx
fn Place.put(self: Place, p: Vec3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Place`](#struct-place) | — |
| `p` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Vec3`](std.vec.md#struct-vec3)

<a id="fn-place-after"></a>
### `fn` `Place.after`

先做 `other`，再做自己。身体的位置 `.after` 骨头的位置，就是骨头在世界里的位置。

```fx
fn Place.after(self: Place, other: Place) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Place`](#struct-place) | — |
| `other` | 值 | [`Place`](#struct-place) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-place-undo"></a>
### `fn` `Place.undo`

反过来做：`p.undo().put(p.put(v))` 又回到 `v`。

```fx
fn Place.undo(self: Place) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Place`](#struct-place) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-place-pinned"></a>
### `fn` `Place.pinned`

朝向不变，换个位置，让绑定姿势下在 `joint` 的关节正好落在 `at`。

```fx
fn Place.pinned(self: Place, joint: Vec3, at: Vec3) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Place`](#struct-place) | — |
| `joint` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `at` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-facing_along"></a>
### `fn` `facing_along`

以 `along` 为 y 轴、x 轴尽量朝 `hint` 的朝向。

```fx
fn facing_along(along: Vec3, hint: Vec3) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `along` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `hint` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-swing"></a>
### `fn` `swing`

把朝向 `from` 转成朝向 `to` 的那个转动。

```fx
fn swing(from: Place, to: Place) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `from` | 值 | [`Place`](#struct-place) | — |
| `to` | 值 | [`Place`](#struct-place) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-shortest_arc"></a>
### `fn` `shortest_arc`

把方向 `from` 转到方向 `to`，走最近的路。两个方向的长度都要是 1。

```fx
fn shortest_arc(from: Vec3, to: Vec3) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `from` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `to` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-place-blend"></a>
### `fn` `Place.blend`

两个朝向之间，位置也取中间。适合差得不远的两个朝向。

```fx
fn Place.blend(self: Place, other: Place, t: fix) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Place`](#struct-place) | — |
| `other` | 值 | [`Place`](#struct-place) | — |
| `t` | 值 | `fix` | — |

- 返回：[`Place`](#struct-place)

<a id="fn-reach"></a>
### `fn` `reach`

从 `root` 去够 `target`，两节长 `first` 和 `second`，关节朝 `pole` 那边弯。太远就尽量伸直，不会拉长。

```fx
fn reach(root: Vec3, target: Vec3, first: fix, second: fix, pole: Vec3) -> Bent
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `root` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `target` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `first` | 值 | `fix` | — |
| `second` | 值 | `fix` | — |
| `pole` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Bent`](#struct-bent)

<a id="fn-limb"></a>
### `fn` `limb`

绑定姿势下从 `rest_from` 伸到 `rest_to` 的一节，现在从 `from` 伸向 `to`。
`rest_out` 和 `out` 是这一节的正面在前后两个姿势里各朝哪边，决定它绕自己怎么转。

```fx
fn limb(rest_from: Vec3, rest_to: Vec3, rest_out: Vec3, from: Vec3, to: Vec3, out: Vec3) -> Place
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `rest_from` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `rest_to` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `rest_out` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `from` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `to` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `out` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Place`](#struct-place)

<a id="fn-array-matrices"></a>
### `fn` `Array.matrices`

每块骨头十二个数，按行排的三乘四矩阵。带骨骼的模型就要这个。

```fx
fn Array.matrices(self: ref [Place]) -> [f32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[`[`Place`](#struct-place)`]` | — |

- 返回：`[f32]`
