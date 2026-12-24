# `std.vec`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Vec2`](#struct-vec2)
  - [`Vec3`](#struct-vec3)
  - [`Int2`](#struct-int2)
  - [`Int3`](#struct-int3)
- [函数](#section-fn)
  - [`vec2`](#fn-vec2)
  - [`vec3`](#fn-vec3)
  - [`int2`](#fn-int2)
  - [`int3`](#fn-int3)
  - [`Vec2.plus`](#fn-vec2-plus)
  - [`Vec2.minus`](#fn-vec2-minus)
  - [`Vec2.times`](#fn-vec2-times)
  - [`Vec2.dot`](#fn-vec2-dot)
  - [`Vec2.cross`](#fn-vec2-cross)
  - [`Vec2.length`](#fn-vec2-length)
  - [`Vec2.distance`](#fn-vec2-distance)
  - [`Vec2.normalized`](#fn-vec2-normalized)
  - [`Vec2.lerp`](#fn-vec2-lerp)
  - [`Vec2.rotated`](#fn-vec2-rotated)
  - [`Vec2.angle`](#fn-vec2-angle)
  - [`Vec2.cell`](#fn-vec2-cell)
  - [`Vec3.plus`](#fn-vec3-plus)
  - [`Vec3.minus`](#fn-vec3-minus)
  - [`Vec3.times`](#fn-vec3-times)
  - [`Vec3.dot`](#fn-vec3-dot)
  - [`Vec3.cross`](#fn-vec3-cross)
  - [`Vec3.length`](#fn-vec3-length)
  - [`Vec3.distance`](#fn-vec3-distance)
  - [`Vec3.normalized`](#fn-vec3-normalized)
  - [`Vec3.lerp`](#fn-vec3-lerp)
  - [`Vec3.cell`](#fn-vec3-cell)
  - [`facing`](#fn-facing)
  - [`Int2.plus`](#fn-int2-plus)
  - [`Int2.minus`](#fn-int2-minus)
  - [`Int2.times`](#fn-int2-times)
  - [`Int2.steps`](#fn-int2-steps)
  - [`Int2.king_steps`](#fn-int2-king_steps)
  - [`Int2.center`](#fn-int2-center)
  - [`Int3.plus`](#fn-int3-plus)
  - [`Int3.minus`](#fn-int3-minus)
  - [`Int3.times`](#fn-int3-times)
  - [`Int3.steps`](#fn-int3-steps)
  - [`Int3.center`](#fn-int3-center)

<a id="section-struct"></a>
## 结构

<a id="struct-vec2"></a>
### `struct` `Vec2`

```fx
struct Vec2
```

#### 字段 `x`

- 类型：`fix`

```fx
x: fix
```

#### 字段 `y`

- 类型：`fix`

```fx
y: fix
```

<a id="struct-vec3"></a>
### `struct` `Vec3`

```fx
struct Vec3
```

#### 字段 `x`

- 类型：`fix`

```fx
x: fix
```

#### 字段 `y`

- 类型：`fix`

```fx
y: fix
```

#### 字段 `z`

- 类型：`fix`

```fx
z: fix
```

<a id="struct-int2"></a>
### `struct` `Int2`

```fx
struct Int2
```

#### 字段 `x`

- 类型：`i32`

```fx
x: i32
```

#### 字段 `y`

- 类型：`i32`

```fx
y: i32
```

<a id="struct-int3"></a>
### `struct` `Int3`

```fx
struct Int3
```

#### 字段 `x`

- 类型：`i32`

```fx
x: i32
```

#### 字段 `y`

- 类型：`i32`

```fx
y: i32
```

#### 字段 `z`

- 类型：`i32`

```fx
z: i32
```

<a id="section-fn"></a>
## 函数

<a id="fn-vec2"></a>
### `fn` `vec2`

```fx
fn vec2(x: fix, y: fix) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-vec3"></a>
### `fn` `vec3`

```fx
fn vec3(x: fix, y: fix, z: fix) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |
| `y` | 值 | `fix` | — |
| `z` | 值 | `fix` | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-int2"></a>
### `fn` `int2`

```fx
fn int2(x: i32, y: i32) -> Int2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |

- 返回：[`Int2`](#struct-int2)

<a id="fn-int3"></a>
### `fn` `int3`

```fx
fn int3(x: i32, y: i32, z: i32) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |
| `z` | 值 | `i32` | — |

- 返回：[`Int3`](#struct-int3)

<a id="fn-vec2-plus"></a>
### `fn` `Vec2.plus`

```fx
fn Vec2.plus(self: Vec2, other: Vec2) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `other` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-vec2-minus"></a>
### `fn` `Vec2.minus`

```fx
fn Vec2.minus(self: Vec2, other: Vec2) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `other` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-vec2-times"></a>
### `fn` `Vec2.times`

```fx
fn Vec2.times(self: Vec2, k: fix) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `k` | 值 | `fix` | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-vec2-dot"></a>
### `fn` `Vec2.dot`

```fx
fn Vec2.dot(self: Vec2, other: Vec2) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `other` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：`fix`

<a id="fn-vec2-cross"></a>
### `fn` `Vec2.cross`

正数表示 `other` 在 `self` 的逆时针一侧。

```fx
fn Vec2.cross(self: Vec2, other: Vec2) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `other` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：`fix`

<a id="fn-vec2-length"></a>
### `fn` `Vec2.length`

长度。先按最长的一边缩小再算，坐标很大也不会越界。

```fx
fn Vec2.length(self: Vec2) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：`fix`

<a id="fn-vec2-distance"></a>
### `fn` `Vec2.distance`

```fx
fn Vec2.distance(self: Vec2, other: Vec2) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `other` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：`fix`

<a id="fn-vec2-normalized"></a>
### `fn` `Vec2.normalized`

同方向、长度为 1 的向量；零向量还是零向量。

```fx
fn Vec2.normalized(self: Vec2) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-vec2-lerp"></a>
### `fn` `Vec2.lerp`

```fx
fn Vec2.lerp(self: Vec2, other: Vec2, t: fix) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `other` | 值 | [`Vec2`](#struct-vec2) | — |
| `t` | 值 | `fix` | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-vec2-rotated"></a>
### `fn` `Vec2.rotated`

逆时针转 `turns` 圈。

```fx
fn Vec2.rotated(self: Vec2, turns: fix) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |
| `turns` | 值 | `fix` | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-vec2-angle"></a>
### `fn` `Vec2.angle`

方向的角度，见 `angle_of`。

```fx
fn Vec2.angle(self: Vec2) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：`fix`

<a id="fn-vec2-cell"></a>
### `fn` `Vec2.cell`

所在的格子。

```fx
fn Vec2.cell(self: Vec2) -> Int2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec2`](#struct-vec2) | — |

- 返回：[`Int2`](#struct-int2)

<a id="fn-vec3-plus"></a>
### `fn` `Vec3.plus`

```fx
fn Vec3.plus(self: Vec3, other: Vec3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |
| `other` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-vec3-minus"></a>
### `fn` `Vec3.minus`

```fx
fn Vec3.minus(self: Vec3, other: Vec3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |
| `other` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-vec3-times"></a>
### `fn` `Vec3.times`

```fx
fn Vec3.times(self: Vec3, k: fix) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |
| `k` | 值 | `fix` | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-vec3-dot"></a>
### `fn` `Vec3.dot`

```fx
fn Vec3.dot(self: Vec3, other: Vec3) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |
| `other` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：`fix`

<a id="fn-vec3-cross"></a>
### `fn` `Vec3.cross`

同时垂直于两者的向量，方向按右手定则。

```fx
fn Vec3.cross(self: Vec3, other: Vec3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |
| `other` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-vec3-length"></a>
### `fn` `Vec3.length`

```fx
fn Vec3.length(self: Vec3) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：`fix`

<a id="fn-vec3-distance"></a>
### `fn` `Vec3.distance`

```fx
fn Vec3.distance(self: Vec3, other: Vec3) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |
| `other` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：`fix`

<a id="fn-vec3-normalized"></a>
### `fn` `Vec3.normalized`

```fx
fn Vec3.normalized(self: Vec3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-vec3-lerp"></a>
### `fn` `Vec3.lerp`

```fx
fn Vec3.lerp(self: Vec3, other: Vec3, t: fix) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |
| `other` | 值 | [`Vec3`](#struct-vec3) | — |
| `t` | 值 | `fix` | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-vec3-cell"></a>
### `fn` `Vec3.cell`

```fx
fn Vec3.cell(self: Vec3) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Vec3`](#struct-vec3) | — |

- 返回：[`Int3`](#struct-int3)

<a id="fn-facing"></a>
### `fn` `facing`

从水平转角和俯仰角得到视线方向，y 轴朝上，两个角都是 0 时朝 +x。

```fx
fn facing(yaw: fix, pitch: fix) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `yaw` | 值 | `fix` | — |
| `pitch` | 值 | `fix` | — |

- 返回：[`Vec3`](#struct-vec3)

<a id="fn-int2-plus"></a>
### `fn` `Int2.plus`

```fx
fn Int2.plus(self: Int2, other: Int2) -> Int2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int2`](#struct-int2) | — |
| `other` | 值 | [`Int2`](#struct-int2) | — |

- 返回：[`Int2`](#struct-int2)

<a id="fn-int2-minus"></a>
### `fn` `Int2.minus`

```fx
fn Int2.minus(self: Int2, other: Int2) -> Int2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int2`](#struct-int2) | — |
| `other` | 值 | [`Int2`](#struct-int2) | — |

- 返回：[`Int2`](#struct-int2)

<a id="fn-int2-times"></a>
### `fn` `Int2.times`

```fx
fn Int2.times(self: Int2, k: i32) -> Int2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int2`](#struct-int2) | — |
| `k` | 值 | `i32` | — |

- 返回：[`Int2`](#struct-int2)

<a id="fn-int2-steps"></a>
### `fn` `Int2.steps`

只能横竖走时的步数。

```fx
fn Int2.steps(self: Int2, other: Int2) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int2`](#struct-int2) | — |
| `other` | 值 | [`Int2`](#struct-int2) | — |

- 返回：`i32`

<a id="fn-int2-king_steps"></a>
### `fn` `Int2.king_steps`

也能斜着走时的步数。

```fx
fn Int2.king_steps(self: Int2, other: Int2) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int2`](#struct-int2) | — |
| `other` | 值 | [`Int2`](#struct-int2) | — |

- 返回：`i32`

<a id="fn-int2-center"></a>
### `fn` `Int2.center`

格子的中心。

```fx
fn Int2.center(self: Int2) -> Vec2
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int2`](#struct-int2) | — |

- 返回：[`Vec2`](#struct-vec2)

<a id="fn-int3-plus"></a>
### `fn` `Int3.plus`

```fx
fn Int3.plus(self: Int3, other: Int3) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int3`](#struct-int3) | — |
| `other` | 值 | [`Int3`](#struct-int3) | — |

- 返回：[`Int3`](#struct-int3)

<a id="fn-int3-minus"></a>
### `fn` `Int3.minus`

```fx
fn Int3.minus(self: Int3, other: Int3) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int3`](#struct-int3) | — |
| `other` | 值 | [`Int3`](#struct-int3) | — |

- 返回：[`Int3`](#struct-int3)

<a id="fn-int3-times"></a>
### `fn` `Int3.times`

```fx
fn Int3.times(self: Int3, k: i32) -> Int3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int3`](#struct-int3) | — |
| `k` | 值 | `i32` | — |

- 返回：[`Int3`](#struct-int3)

<a id="fn-int3-steps"></a>
### `fn` `Int3.steps`

```fx
fn Int3.steps(self: Int3, other: Int3) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int3`](#struct-int3) | — |
| `other` | 值 | [`Int3`](#struct-int3) | — |

- 返回：`i32`

<a id="fn-int3-center"></a>
### `fn` `Int3.center`

```fx
fn Int3.center(self: Int3) -> Vec3
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Int3`](#struct-int3) | — |

- 返回：[`Vec3`](#struct-vec3)
