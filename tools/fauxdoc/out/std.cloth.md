# `std.cloth`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Strand`](#struct-strand)
  - [`Capsule`](#struct-capsule)
  - [`Seam`](#struct-seam)
  - [`Cloth`](#struct-cloth)
  - [`Thread`](#struct-thread)
- [函数](#section-fn)
  - [`cloth`](#fn-cloth)
  - [`Cloth.hang`](#fn-cloth-hang)
  - [`Cloth.step`](#fn-cloth-step)
  - [`Cloth.settle`](#fn-cloth-settle)
  - [`Cloth.sew`](#fn-cloth-sew)
  - [`Cloth.places`](#fn-cloth-places)
  - [`Capsule.outside`](#fn-capsule-outside)

<a id="section-struct"></a>
## 结构

<a id="struct-strand"></a>
### `struct` `Strand`

一条。`points` 是绑定姿势下各颗珠子的位置，相邻两颗之间的距离永远不变。

```fx
struct Strand
```

#### 字段 `bone`

钉在哪块骨头上。

- 类型：`i32`

```fx
bone: i32
```

#### 字段 `points`

- 类型：`[`[`Vec3`](std.vec.md#struct-vec3)`]`

```fx
points: [Vec3]
```

#### 字段 `stiff`

每六十分之一秒往原来的形状靠多少，0 是软绳，接近 1 就是硬的；越往末端越软。

- 类型：`fix` · 默认值：`0.2`

```fx
stiff: fix = 0.2
```

#### 字段 `drag`

每秒损失多少倍的速度。布兜风，大一些；头发小一些。

- 类型：`fix` · 默认值：`3.4`

```fx
drag: fix = 3.4
```

#### 字段 `collides`

要不要绕开身体。

- 类型：`bool` · 默认值：`true`

```fx
collides: bool = true
```

#### 字段 `ignore`

不用绕开的骨头。搭在胳膊上的布不必和胳膊较劲。

- 类型：`[i32]` · 默认值：`[]`

```fx
ignore: [i32] = []
```

<a id="struct-capsule"></a>
### `struct` `Capsule`

身体的一段，飘的东西进不去：从 `a` 到 `b` 的圆棒，两头可以不一样粗。

```fx
struct Capsule
```

#### 字段 `bone`

- 类型：`i32`

```fx
bone: i32
```

#### 字段 `a`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
a: Vec3
```

#### 字段 `b`

- 类型：[`Vec3`](std.vec.md#struct-vec3)

```fx
b: Vec3
```

#### 字段 `ra`

- 类型：`fix`

```fx
ra: fix
```

#### 字段 `rb`

- 类型：`fix`

```fx
rb: fix
```

<a id="struct-seam"></a>
### `struct` `Seam`

两条相邻的缝在一起，这样整片才像一块布。写的是第几条，珠子一颗对一颗。

```fx
struct Seam
```

#### 字段 `left`

- 类型：`i32`

```fx
left: i32
```

#### 字段 `right`

- 类型：`i32`

```fx
right: i32
```

<a id="struct-cloth"></a>
### `struct` `Cloth`

用 `cloth` 造出来，再一条条 `hang` 上去。

```fx
struct Cloth
```

#### 字段 `seams`

- 类型：`[`[`Seam`](#struct-seam)`]` · 默认值：`[]`

```fx
seams: [Seam] = []
```

#### 字段 `floor`

地面有多高，没有就一直垂下去。

- 类型：`fix?` · 默认值：`none`

```fx
floor: fix? = none
```

#### 字段 `beads`

每颗珠子现在在哪、上一步在哪，按挂上去的次序排。

- 类型：`[`[`Vec3`](std.vec.md#struct-vec3)`]` · 默认值：`[]`

```fx
beads: [Vec3] = []
```

#### 字段 `past`

- 类型：`[`[`Vec3`](std.vec.md#struct-vec3)`]` · 默认值：`[]`

```fx
past: [Vec3] = []
```

#### 字段 `rest`

下面这些由 `hang` 填好。每颗珠子在绑定姿势下的位置、每条的珠子从哪颗到哪颗、它要绕开哪几段身体。

- 类型：`[`[`Vec3`](std.vec.md#struct-vec3)`]` · 默认值：`[]`

```fx
rest: [Vec3] = []
```

#### 字段 `threads`

- 类型：`[`[`Thread`](#struct-thread)`]` · 默认值：`[]`

```fx
threads: [Thread] = []
```

#### 字段 `solids`

- 类型：`[`[`Capsule`](#struct-capsule)`]` · 默认值：`[]`

```fx
solids: [Capsule] = []
```

#### 字段 `touches`

- 类型：`[i32]` · 默认值：`[]`

```fx
touches: [i32] = []
```

<a id="struct-thread"></a>
### `struct` `Thread`

```fx
struct Thread
```

#### 字段 `bone`

- 类型：`i32`

```fx
bone: i32
```

#### 字段 `from`

- 类型：`i32`

```fx
from: i32
```

#### 字段 `to`

- 类型：`i32`

```fx
to: i32
```

#### 字段 `stiff`

- 类型：`fix`

```fx
stiff: fix
```

#### 字段 `drag`

- 类型：`fix`

```fx
drag: fix
```

#### 字段 `touch_from`

- 类型：`i32`

```fx
touch_from: i32
```

#### 字段 `touch_to`

- 类型：`i32`

```fx
touch_to: i32
```

<a id="section-fn"></a>
## 函数

<a id="fn-cloth"></a>
### `fn` `cloth`

一块还没有挂东西的布，`solids` 是它进不去的身体。

```fx
fn cloth(solids: [Capsule] = []) -> Cloth
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `solids` | 值 | `[`[`Capsule`](#struct-capsule)`]` | `[]` |

- 返回：[`Cloth`](#struct-cloth)

<a id="fn-cloth-hang"></a>
### `fn` `Cloth.hang`

挂上一条，返回它是第几条。

```fx
fn Cloth.hang(self: inout Cloth, strand: Strand) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Cloth`](#struct-cloth) | — |
| `strand` | 值 | [`Strand`](#struct-strand) | — |

- 返回：`i32`

<a id="fn-cloth-step"></a>
### `fn` `Cloth.step`

过去 `time` 秒。`bones` 是每块骨头现在的位置，`weight` 是往下坠的加速度，
`wind` 告诉每颗珠子它那里的风有多大。

```fx
fn Cloth.step(self: inout Cloth, bones: ref [Place], time: fix, weight: fix, wind: fn(Vec3) -> Vec3)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Cloth`](#struct-cloth) | — |
| `bones` | `ref` | `[`[`Place`](std.rig.md#struct-place)`]` | — |
| `time` | 值 | `fix` | — |
| `weight` | 值 | `fix` | — |
| `wind` | 值 | `fn(`[`Vec3`](std.vec.md#struct-vec3)`) -> `[`Vec3`](std.vec.md#struct-vec3) | — |

<a id="fn-cloth-settle"></a>
### `fn` `Cloth.settle`

立刻回到原来的形状，停住不动。瞬移之后用它，免得整条布从老地方甩过来。

```fx
fn Cloth.settle(self: inout Cloth, bones: ref [Place])
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Cloth`](#struct-cloth) | — |
| `bones` | `ref` | `[`[`Place`](std.rig.md#struct-place)`]` | — |

<a id="fn-cloth-sew"></a>
### `fn` `Cloth.sew`

缝在一起的珠子不许扯开，也不许叠死。

```fx
fn Cloth.sew(self: inout Cloth)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Cloth`](#struct-cloth) | — |

<a id="fn-cloth-places"></a>
### `fn` `Cloth.places`

每两颗相邻的珠子之间算一块骨头，按挂上去的次序排好。`bones` 和 `step` 时的一样。

```fx
fn Cloth.places(self: ref Cloth, bones: ref [Place]) -> [Place]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Cloth`](#struct-cloth) | — |
| `bones` | `ref` | `[`[`Place`](std.rig.md#struct-place)`]` | — |

- 返回：`[`[`Place`](std.rig.md#struct-place)`]`

<a id="fn-capsule-outside"></a>
### `fn` `Capsule.outside`

落进圆棒里的点推到表面，外面的点不动。

```fx
fn Capsule.outside(self: Capsule, p: Vec3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Capsule`](#struct-capsule) | — |
| `p` | 值 | [`Vec3`](std.vec.md#struct-vec3) | — |

- 返回：[`Vec3`](std.vec.md#struct-vec3)
