# `std.voxel`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Box`](#struct-box)
  - [`Ray`](#struct-ray)
  - [`Body`](#struct-body)
- [常量](#section-const)
  - [`chunk_bits`](#const-chunk_bits)
  - [`never`](#const-never)
  - [`still`](#const-still)
- [函数](#section-fn)
  - [`chunk_of`](#fn-chunk_of)
  - [`chunk_origin`](#fn-chunk_origin)
  - [`chunk_slot`](#fn-chunk_slot)
  - [`pack`](#fn-pack)
  - [`unpack`](#fn-unpack)
  - [`coordinate`](#fn-coordinate)
  - [`sides`](#fn-sides)
  - [`opposite_side`](#fn-opposite_side)
  - [`Box.size`](#fn-box-size)
  - [`Box.has`](#fn-box-has)
  - [`Box.is_empty`](#fn-box-is_empty)
  - [`Box.meet`](#fn-box-meet)
  - [`Box.overlaps`](#fn-box-overlaps)
  - [`ray`](#fn-ray)
  - [`way_sign`](#fn-way_sign)
  - [`stride_of`](#fn-stride_of)
  - [`first_wall`](#fn-first_wall)
  - [`Ray.advance`](#fn-ray-advance)
  - [`body`](#fn-body)
  - [`block_body`](#fn-block_body)
  - [`Body.moved`](#fn-body-moved)
  - [`Body.touches`](#fn-body-touches)
  - [`Body.blocks`](#fn-body-blocks)
  - [`Body.clip_x`](#fn-body-clip_x)
  - [`Body.clip_y`](#fn-body-clip_y)
  - [`Body.clip_z`](#fn-body-clip_z)
  - [`clip`](#fn-clip)

<a id="section-struct"></a>
## 结构

<a id="struct-box"></a>
### `struct` `Box`

从 `low` 到 `high`，`high` 那一边不算在内，所以挨着的盒子不重叠，边长就是相减。

```fx
struct Box
```

#### 字段 `low`

- 类型：[`Int3`](std.vec.md#struct-int3)

```fx
low: Int3
```

#### 字段 `high`

- 类型：[`Int3`](std.vec.md#struct-int3)

```fx
high: Int3
```

<a id="struct-ray"></a>
### `struct` `Ray`

沿一条直线依次走过每个方块，一个也不漏。用来瞄准、放方块、判断看不看得见：

    var r = ray(eye, look)
    while r.distance < 6.0 {
        if is_solid(r.block) { return r }      // 打中 r.block，命中的面朝 r.face
        r.advance()
    }

```fx
struct Ray
```

#### 字段 `block`

现在所在的方块。

- 类型：[`Int3`](std.vec.md#struct-int3)

```fx
block: Int3
```

#### 字段 `face`

进入这个方块时穿过的那一面朝哪边，也就是新方块该放的方向；还在起点时是零。

- 类型：[`Int3`](std.vec.md#struct-int3)

```fx
face: Int3
```

#### 字段 `distance`

进入这个方块时离起点多远。

- 类型：`fix`

```fx
distance: fix
```

#### 字段 `step`

每个方向往哪边走，走一格要多长，下一次过界在多远。

- 类型：[`Int3`](std.vec.md#struct-int3)

```fx
step: Int3
```

#### 字段 `stride`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
stride: Vec3
```

#### 字段 `next`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
next: Vec3
```

<a id="struct-body"></a>
### `struct` `Body`

占据空间的一个长方体，坐标是定点数。

```fx
struct Body
```

#### 字段 `low`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
low: Vec3
```

#### 字段 `high`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
high: Vec3
```

<a id="section-const"></a>
## 常量

<a id="const-chunk_bits"></a>
### `const` `chunk_bits`

区块的边长是 `1 << chunk_bits`，也就是 16。

- 类型：`i32`

```fx
const chunk_bits: i32 = 4
```

<a id="const-never"></a>
### `const` `never`

几乎不动的方向当作永远不过界，免得相除越界。

- 类型：`fix`

```fx
const never: fix = 1000000.0
```

<a id="const-still"></a>
### `const` `still`

- 类型：`fix`

```fx
const still: fix = 0.00001
```

<a id="section-fn"></a>
## 函数

<a id="fn-chunk_of"></a>
### `fn` `chunk_of`

方块所在的区块。负坐标也对：-1 在 -1 号区块。

```fx
fn chunk_of(block: Int3) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `block` | 值 | [`Int3`](std.vec.md#struct-int3) | — |

- 返回：[`Int3`](std.vec.md#struct-int3)

<a id="fn-chunk_origin"></a>
### `fn` `chunk_origin`

区块里第一个方块的坐标。

```fx
fn chunk_origin(chunk: Int3) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `chunk` | 值 | [`Int3`](std.vec.md#struct-int3) | — |

- 返回：[`Int3`](std.vec.md#struct-int3)

<a id="fn-chunk_slot"></a>
### `fn` `chunk_slot`

方块在自己的区块数组里的下标，0 到 4095。先沿 x，再沿 z，最后沿 y，同一层的挨在一起。

```fx
fn chunk_slot(block: Int3) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `block` | 值 | [`Int3`](std.vec.md#struct-int3) | — |

- 返回：`i32`

<a id="fn-pack"></a>
### `fn` `pack`

三个坐标压成一个数，每个 21 位，能存 -1048576 到 1048575。适合当键或者排序。

```fx
fn pack(at: Int3) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `at` | 值 | [`Int3`](std.vec.md#struct-int3) | — |

- 返回：`i64`

<a id="fn-unpack"></a>
### `fn` `unpack`

`pack` 的反面。

```fx
fn unpack(packed: i64) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `packed` | 值 | `i64` | — |

- 返回：[`Int3`](std.vec.md#struct-int3)

<a id="fn-coordinate"></a>
### `fn` `coordinate`

```fx
fn coordinate(packed: i64) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `packed` | 值 | `i64` | — |

- 返回：`i32`

<a id="fn-sides"></a>
### `fn` `sides`

六个面朝外的方向。`side` 与 `opposite_side(side)` 是相对的两面。

```fx
fn sides() -> [Int3]
```

- 返回：`[`[`Int3`](std.vec.md#struct-int3)`]`

<a id="fn-opposite_side"></a>
### `fn` `opposite_side`

```fx
fn opposite_side(side: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `side` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-box-size"></a>
### `fn` `Box.size`

```fx
fn Box.size(self: Box) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Box`](#struct-box) | — |

- 返回：[`Int3`](std.vec.md#struct-int3)

<a id="fn-box-has"></a>
### `fn` `Box.has`

```fx
fn Box.has(self: Box, at: Int3) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Box`](#struct-box) | — |
| `at` | 值 | [`Int3`](std.vec.md#struct-int3) | — |

- 返回：`bool`

<a id="fn-box-is_empty"></a>
### `fn` `Box.is_empty`

```fx
fn Box.is_empty(self: Box) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Box`](#struct-box) | — |

- 返回：`bool`

<a id="fn-box-meet"></a>
### `fn` `Box.meet`

两个盒子共有的部分，可能是空的。

```fx
fn Box.meet(self: Box, other: Box) -> Box
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Box`](#struct-box) | — |
| `other` | 值 | [`Box`](#struct-box) | — |

- 返回：[`Box`](#struct-box)

<a id="fn-box-overlaps"></a>
### `fn` `Box.overlaps`

```fx
fn Box.overlaps(self: Box, other: Box) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Box`](#struct-box) | — |
| `other` | 值 | [`Box`](#struct-box) | — |

- 返回：`bool`

<a id="fn-ray"></a>
### `fn` `ray`

从 `origin` 朝 `direction` 出发，`direction` 不必是单位长度；零向量哪里也不去。

```fx
fn ray(origin: Vec3, direction: Vec3) -> Ray
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `origin` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `direction` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Ray`](#struct-ray)

<a id="fn-way_sign"></a>
### `fn` `way_sign`

```fx
fn way_sign(along: fix) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `along` | 值 | `fix` | — |

- 返回：`i32`

<a id="fn-stride_of"></a>
### `fn` `stride_of`

```fx
fn stride_of(along: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `along` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-first_wall"></a>
### `fn` `first_wall`

```fx
fn first_wall(origin: fix, along: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `origin` | 值 | `fix` | — |
| `along` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-ray-advance"></a>
### `fn` `Ray.advance`

走进下一个方块。同时碰到几面墙时按 x、y、z 的次序一次过一面。

```fx
fn Ray.advance(self: inout Ray)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Ray`](#struct-ray) | — |

<a id="fn-body"></a>
### `fn` `body`

脚下正中在 `feet`、宽 `width`、高 `height` 的身体。

```fx
fn body(feet: Vec3, width: fix, height: fix) -> Body
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `feet` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |
| `width` | 值 | `fix` | — |
| `height` | 值 | `fix` | — |

- 返回：[`Body`](#struct-body)

<a id="fn-block_body"></a>
### `fn` `block_body`

一个方块占的空间。

```fx
fn block_body(at: Int3) -> Body
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `at` | 值 | [`Int3`](std.vec.md#struct-int3) | — |

- 返回：[`Body`](#struct-body)

<a id="fn-body-moved"></a>
### `fn` `Body.moved`

```fx
fn Body.moved(self: Body, by: Vec3) -> Body
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Body`](#struct-body) | — |
| `by` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Body`](#struct-body)

<a id="fn-body-touches"></a>
### `fn` `Body.touches`

两个身体真的重叠；只是贴着不算。

```fx
fn Body.touches(self: Body, other: Body) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Body`](#struct-body) | — |
| `other` | 值 | [`Body`](#struct-body) | — |

- 返回：`bool`

<a id="fn-body-blocks"></a>
### `fn` `Body.blocks`

身体从现在的位置移动 `by` 的路上可能碰到的方块。只要检查这些就够了。

```fx
fn Body.blocks(self: Body, by: Vec3) -> Box
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Body`](#struct-body) | — |
| `by` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Box`](#struct-box)

<a id="fn-body-clip_x"></a>
### `fn` `Body.clip_x`

沿一个轴移动 `by`，被 `wall` 挡住时能走多远。先对路上每个实心方块求一遍 y，移动，再求 x，再求 z，
就是方块世界里走路和落地的算法：贴着墙能滑，不会穿过去，也不会嵌进去。

```fx
fn Body.clip_x(self: Body, wall: Body, by: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Body`](#struct-body) | — |
| `wall` | 值 | [`Body`](#struct-body) | — |
| `by` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-body-clip_y"></a>
### `fn` `Body.clip_y`

```fx
fn Body.clip_y(self: Body, wall: Body, by: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Body`](#struct-body) | — |
| `wall` | 值 | [`Body`](#struct-body) | — |
| `by` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-body-clip_z"></a>
### `fn` `Body.clip_z`

```fx
fn Body.clip_z(self: Body, wall: Body, by: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Body`](#struct-body) | — |
| `wall` | 值 | [`Body`](#struct-body) | — |
| `by` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-clip"></a>
### `fn` `clip`

```fx
fn clip(low: fix, high: fix, wall_low: fix, wall_high: fix, by: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `low` | 值 | `fix` | — |
| `high` | 值 | `fix` | — |
| `wall_low` | 值 | `fix` | — |
| `wall_high` | 值 | `fix` | — |
| `by` | 值 | `fix` | — |

- 返回：`fix`
