# `std.color`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Rgb`](#struct-rgb)
  - [`Hsv`](#struct-hsv)
- [函数](#section-fn)
  - [`rgb`](#fn-rgb)
  - [`hex`](#fn-hex)
  - [`byte_of`](#fn-byte_of)
  - [`Rgb.to_hex`](#fn-rgb-to_hex)
  - [`hex_byte`](#fn-hex_byte)
  - [`hex_digit`](#fn-hex_digit)
  - [`Rgb.pack`](#fn-rgb-pack)
  - [`hsv`](#fn-hsv)
  - [`hue_part`](#fn-hue_part)
  - [`Rgb.to_hsv`](#fn-rgb-to_hsv)
  - [`Rgb.mix`](#fn-rgb-mix)
  - [`Rgb.tint`](#fn-rgb-tint)
  - [`Rgb.brightness`](#fn-rgb-brightness)
  - [`Array.gradient`](#fn-array-gradient)
  - [`distinct`](#fn-distinct)

<a id="section-struct"></a>
## 结构

<a id="struct-rgb"></a>
### `struct` `Rgb`

```fx
struct Rgb
```

#### 字段 `r`

- 类型：`fix`

```fx
r: fix
```

#### 字段 `g`

- 类型：`fix`

```fx
g: fix
```

#### 字段 `b`

- 类型：`fix`

```fx
b: fix
```

<a id="struct-hsv"></a>
### `struct` `Hsv`

色相、鲜艳程度、明亮程度。色相以圈为单位：0 红，1/3 绿，2/3 蓝，再转回红。

```fx
struct Hsv
```

#### 字段 `h`

- 类型：`fix`

```fx
h: fix
```

#### 字段 `s`

- 类型：`fix`

```fx
s: fix
```

#### 字段 `v`

- 类型：`fix`

```fx
v: fix
```

<a id="section-fn"></a>
## 函数

<a id="fn-rgb"></a>
### `fn` `rgb`

```fx
fn rgb(r: fix, g: fix, b: fix) -> Rgb
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `r` | 值 | `fix` | — |
| `g` | 值 | `fix` | — |
| `b` | 值 | `fix` | — |

- 返回：[`Rgb`](#struct-rgb)

<a id="fn-hex"></a>
### `fn` `hex`

读 `"#ff8800"` 或 `"ff8800"`；写得不对就是 `none`。

```fx
fn hex(text: Text) -> Rgb?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |

- 返回：[`Rgb`](#struct-rgb)`?`

<a id="fn-byte_of"></a>
### `fn` `byte_of`

分量换成 0 到 255。

```fx
fn byte_of(part: fix) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `part` | 值 | `fix` | — |

- 返回：`i32`

<a id="fn-rgb-to_hex"></a>
### `fn` `Rgb.to_hex`

写成 `"#ff8800"`。

```fx
fn Rgb.to_hex(self: Rgb) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Rgb`](#struct-rgb) | — |

- 返回：`Text`

<a id="fn-hex_byte"></a>
### `fn` `hex_byte`

```fx
fn hex_byte(n: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `n` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-hex_digit"></a>
### `fn` `hex_digit`

```fx
fn hex_digit(n: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `n` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-rgb-pack"></a>
### `fn` `Rgb.pack`

压成一个 `0xRRGGBB` 的整数。

```fx
fn Rgb.pack(self: Rgb) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Rgb`](#struct-rgb) | — |

- 返回：`i32`

<a id="fn-hsv"></a>
### `fn` `hsv`

```fx
fn hsv(h: fix, s: fix, v: fix) -> Rgb
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `h` | 值 | `fix` | — |
| `s` | 值 | `fix` | — |
| `v` | 值 | `fix` | — |

- 返回：[`Rgb`](#struct-rgb)

<a id="fn-hue_part"></a>
### `fn` `hue_part`

```fx
fn hue_part(around: fix, shift: fix, s: fix, v: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `around` | 值 | `fix` | — |
| `shift` | 值 | `fix` | — |
| `s` | 值 | `fix` | — |
| `v` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-rgb-to_hsv"></a>
### `fn` `Rgb.to_hsv`

```fx
fn Rgb.to_hsv(self: Rgb) -> Hsv
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Rgb`](#struct-rgb) | — |

- 返回：[`Hsv`](#struct-hsv)

<a id="fn-rgb-mix"></a>
### `fn` `Rgb.mix`

混合：`t` 是 `other` 占的比例。

```fx
fn Rgb.mix(self: Rgb, other: Rgb, t: fix) -> Rgb
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Rgb`](#struct-rgb) | — |
| `other` | 值 | [`Rgb`](#struct-rgb) | — |
| `t` | 值 | `fix` | — |

- 返回：[`Rgb`](#struct-rgb)

<a id="fn-rgb-tint"></a>
### `fn` `Rgb.tint`

相乘：染色、打光。

```fx
fn Rgb.tint(self: Rgb, other: Rgb) -> Rgb
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Rgb`](#struct-rgb) | — |
| `other` | 值 | [`Rgb`](#struct-rgb) | — |

- 返回：[`Rgb`](#struct-rgb)

<a id="fn-rgb-brightness"></a>
### `fn` `Rgb.brightness`

人眼觉得有多亮，绿的比蓝的亮得多。挑黑字还是白字时用。

```fx
fn Rgb.brightness(self: Rgb) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Rgb`](#struct-rgb) | — |

- 返回：`fix`

<a id="fn-array-gradient"></a>
### `fn` `Array.gradient`

沿着几种颜色走，`t` 从 0 到 1：地形的海蓝、沙黄、草绿、雪白就是一条，写作 `[blue, sand, green, white].gradient(height)`。

```fx
fn Array.gradient(self: ref [Rgb], t: fix) -> Rgb
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[`[`Rgb`](#struct-rgb)`]` | — |
| `t` | 值 | `fix` | — |

- 返回：[`Rgb`](#struct-rgb)

<a id="fn-distinct"></a>
### `fn` `distinct`

第 `i` 种颜色，要多少种就有多少种，相邻的差得很开。给玩家、阵营和图表的线条上色。

```fx
fn distinct(i: i32) -> Rgb
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `i` | 值 | `i32` | — |

- 返回：[`Rgb`](#struct-rgb)
