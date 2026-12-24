# `std.canvas`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Canvas`](#struct-canvas)
- [函数](#section-fn)
  - [`canvas`](#fn-canvas)
  - [`ink`](#fn-ink)
  - [`Canvas.dot`](#fn-canvas-dot)
  - [`Canvas.stamp`](#fn-canvas-stamp)
  - [`Canvas.write`](#fn-canvas-write)
  - [`Canvas.line`](#fn-canvas-line)
  - [`Canvas.fill`](#fn-canvas-fill)
  - [`Canvas.frame`](#fn-canvas-frame)
  - [`Canvas.circle`](#fn-canvas-circle)
  - [`Canvas.lines`](#fn-canvas-lines)
  - [`Canvas.show`](#fn-canvas-show)
  - [`shade`](#fn-shade)
  - [`one_of`](#fn-one_of)
  - [`sparkline`](#fn-sparkline)
  - [`bar`](#fn-bar)
  - [`table`](#fn-table)

<a id="section-struct"></a>
## 结构

<a id="struct-canvas"></a>
### `struct` `Canvas`

画布上每格一个字符，出界的笔画直接不算。

```fx
struct Canvas
```

#### 字段 `area`

- 类型：[`Area`](std.grid.md#struct-area)

```fx
area: Area
```

#### 字段 `cells`

- 类型：`[i32]`

```fx
cells: [i32]
```

<a id="section-fn"></a>
## 函数

<a id="fn-canvas"></a>
### `fn` `canvas`

```fx
fn canvas(w: i32, h: i32) -> Canvas
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `w` | 值 | `i32` | — |
| `h` | 值 | `i32` | — |

- 返回：[`Canvas`](#struct-canvas)

<a id="fn-ink"></a>
### `fn` `ink`

笔画用的字符，取文本的第一个。

```fx
fn ink(mark: Text) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `mark` | 值 | `Text` | — |

- 返回：`i32`

<a id="fn-canvas-dot"></a>
### `fn` `Canvas.dot`

```fx
fn Canvas.dot(self: inout Canvas, x: i32, y: i32, mark: Text)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Canvas`](#struct-canvas) | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |
| `mark` | 值 | `Text` | — |

<a id="fn-canvas-stamp"></a>
### `fn` `Canvas.stamp`

```fx
fn Canvas.stamp(self: inout Canvas, x: i32, y: i32, code: i32)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Canvas`](#struct-canvas) | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |
| `code` | 值 | `i32` | — |

<a id="fn-canvas-write"></a>
### `fn` `Canvas.write`

从 `(x, y)` 往右写字。

```fx
fn Canvas.write(self: inout Canvas, x: i32, y: i32, text: Text)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Canvas`](#struct-canvas) | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |
| `text` | 值 | `Text` | — |

<a id="fn-canvas-line"></a>
### `fn` `Canvas.line`

```fx
fn Canvas.line(self: inout Canvas, from: Int2, to: Int2, mark: Text)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Canvas`](#struct-canvas) | — |
| `from` | 值 | [`Int2`](std.vec.md#struct-int2) | — |
| `to` | 值 | [`Int2`](std.vec.md#struct-int2) | — |
| `mark` | 值 | `Text` | — |

<a id="fn-canvas-fill"></a>
### `fn` `Canvas.fill`

涂满一块，左上角在 `(x, y)`。

```fx
fn Canvas.fill(self: inout Canvas, x: i32, y: i32, w: i32, h: i32, mark: Text)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Canvas`](#struct-canvas) | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |
| `w` | 值 | `i32` | — |
| `h` | 值 | `i32` | — |
| `mark` | 值 | `Text` | — |

<a id="fn-canvas-frame"></a>
### `fn` `Canvas.frame`

画一个框。

```fx
fn Canvas.frame(self: inout Canvas, x: i32, y: i32, w: i32, h: i32)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Canvas`](#struct-canvas) | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |
| `w` | 值 | `i32` | — |
| `h` | 值 | `i32` | — |

<a id="fn-canvas-circle"></a>
### `fn` `Canvas.circle`

画一个圆圈。终端里的字又高又窄，`squash` 传 `true` 时横向拉宽一倍，看起来才是圆的。

```fx
fn Canvas.circle(self: inout Canvas, center: Int2, radius: fix, squash: bool, mark: Text)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Canvas`](#struct-canvas) | — |
| `center` | 值 | [`Int2`](std.vec.md#struct-int2) | — |
| `radius` | 值 | `fix` | — |
| `squash` | 值 | `bool` | — |
| `mark` | 值 | `Text` | — |

<a id="fn-canvas-lines"></a>
### `fn` `Canvas.lines`

一行一条文本，行尾的空格去掉。

```fx
fn Canvas.lines(self: ref Canvas) -> [Text]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Canvas`](#struct-canvas) | — |

- 返回：`[Text]`

<a id="fn-canvas-show"></a>
### `fn` `Canvas.show`

```fx
fn Canvas.show(self: ref Canvas)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Canvas`](#struct-canvas) | — |

<a id="fn-shade"></a>
### `fn` `shade`

从浅到深的一格，`t` 从 0 到 1。画高度图和热力图。

```fx
fn shade(t: fix) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `t` | 值 | `fix` | — |

- 返回：`Text`

<a id="fn-one_of"></a>
### `fn` `one_of`

`marks` 里的一个字符，`t` 从 0 到 1 依次对应从头到尾。地形可以用 `one_of("~~.,\"^A", height)`。

```fx
fn one_of(marks: Text, t: fix) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `marks` | 值 | `Text` | — |
| `t` | 值 | `fix` | — |

- 返回：`Text`

<a id="fn-sparkline"></a>
### `fn` `sparkline`

一行小小的折线图：`▁▂▅█▃`。最小的数最矮，最大的数最高。

```fx
fn sparkline(xs: ref [fix]) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `xs` | `ref` | `[fix]` | — |

- 返回：`Text`

<a id="fn-bar"></a>
### `fn` `bar`

进度条：`bar(0.4, 10)` 是 `████░░░░░░`。

```fx
fn bar(share: fix, width: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `share` | 值 | `fix` | — |
| `width` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-table"></a>
### `fn` `table`

对齐的表格，第一行是表头。中文和英文混排也对得齐。

```fx
fn table(rows: ref [[Text]]) -> [Text]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `rows` | `ref` | `[[Text]]` | — |

- 返回：`[Text]`
