# `std.names`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`NameStyle`](#struct-namestyle)
  - [`Link`](#struct-link)
  - [`Voice`](#struct-voice)
- [函数](#section-fn)
  - [`elven`](#fn-elven)
  - [`dwarven`](#fn-dwarven)
  - [`chinese_place`](#fn-chinese_place)
  - [`NameStyle.make`](#fn-namestyle-make)
  - [`NameStyle.many`](#fn-namestyle-many)
  - [`link_before`](#fn-link_before)
  - [`learn`](#fn-learn)
  - [`Voice.make`](#fn-voice-make)
  - [`find_link`](#fn-find_link)

<a id="section-struct"></a>
## 结构

<a id="struct-namestyle"></a>
### `struct` `NameStyle`

名字的写法：开头、中间、结尾各有哪些音节，中间最多用几个。

```fx
struct NameStyle
```

#### 字段 `starts`

- 类型：`[Text]`

```fx
starts: [Text]
```

#### 字段 `middles`

- 类型：`[Text]`

```fx
middles: [Text]
```

#### 字段 `ends`

- 类型：`[Text]`

```fx
ends: [Text]
```

#### 字段 `longest`

- 类型：`i32` · 默认值：`1`

```fx
longest: i32 = 1
```

<a id="struct-link"></a>
### `struct` `Link`

学到的规律：看见相邻的两个字母，后面可能接什么。0 表示开头之前和结尾之后。

```fx
struct Link
```

#### 字段 `first`

- 类型：`i32`

```fx
first: i32
```

#### 字段 `second`

- 类型：`i32`

```fx
second: i32
```

#### 字段 `next`

- 类型：`i32`

```fx
next: i32
```

<a id="struct-voice"></a>
### `struct` `Voice`

```fx
struct Voice
```

#### 字段 `links`

- 类型：`[`[`Link`](#struct-link)`]`

```fx
links: [Link]
```

<a id="section-fn"></a>
## 函数

<a id="fn-elven"></a>
### `fn` `elven`

几种现成的写法。模组往里加几个音节，整个世界的地名就都带上了它的口音。

```fx
fn elven() -> NameStyle
```

- 返回：[`NameStyle`](#struct-namestyle)

<a id="fn-dwarven"></a>
### `fn` `dwarven`

```fx
fn dwarven() -> NameStyle
```

- 返回：[`NameStyle`](#struct-namestyle)

<a id="fn-chinese_place"></a>
### `fn` `chinese_place`

```fx
fn chinese_place() -> NameStyle
```

- 返回：[`NameStyle`](#struct-namestyle)

<a id="fn-namestyle-make"></a>
### `fn` `NameStyle.make`

照着写法起一个名字。

```fx
fn NameStyle.make(self: ref NameStyle, r: inout Rng) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`NameStyle`](#struct-namestyle) | — |
| `r` | `inout` | [`Rng`](std.random.md#struct-rng) | — |

- 返回：`Text`

<a id="fn-namestyle-many"></a>
### `fn` `NameStyle.many`

起 `count` 个互不相同的名字。写法太少凑不够时，返回的会少一些。

```fx
fn NameStyle.many(self: ref NameStyle, r: inout Rng, count: i32) -> [Text]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`NameStyle`](#struct-namestyle) | — |
| `r` | `inout` | [`Rng`](std.random.md#struct-rng) | — |
| `count` | 值 | `i32` | — |

- 返回：`[Text]`

<a id="fn-link_before"></a>
### `fn` `link_before`

```fx
fn link_before(a: Link, b: Link) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | [`Link`](#struct-link) | — |
| `b` | 值 | [`Link`](#struct-link) | — |

- 返回：`bool`

<a id="fn-learn"></a>
### `fn` `learn`

从一批例子里学。例子越多，起的名字越像，也越不容易照抄。

```fx
fn learn(examples: [Text]) -> Voice
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `examples` | 值 | `[Text]` | — |

- 返回：[`Voice`](#struct-voice)

<a id="fn-voice-make"></a>
### `fn` `Voice.make`

起一个最多 `longest` 个字的新名字。

```fx
fn Voice.make(self: ref Voice, r: inout Rng, longest: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Voice`](#struct-voice) | — |
| `r` | `inout` | [`Rng`](std.random.md#struct-rng) | — |
| `longest` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-find_link"></a>
### `fn` `find_link`

```fx
fn find_link(links: ref [Link], target: Link) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `links` | `ref` | `[`[`Link`](#struct-link)`]` | — |
| `target` | 值 | [`Link`](#struct-link) | — |

- 返回：`i32`
