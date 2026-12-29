# `std.text`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`Text.codes`](#fn-text-codes)（`extern`）
  - [`text_from_codes`](#fn-text_from_codes)（`extern`）
  - [`Text.len`](#fn-text-len)
  - [`Text.slice`](#fn-text-slice)
  - [`piece`](#fn-piece)
  - [`Text.find`](#fn-text-find)
  - [`find_from`](#fn-find_from)
  - [`matches_at`](#fn-matches_at)
  - [`Text.starts_with`](#fn-text-starts_with)
  - [`Text.ends_with`](#fn-text-ends_with)
  - [`Text.split`](#fn-text-split)
  - [`Array.join`](#fn-array-join)
  - [`Text.replace`](#fn-text-replace)
  - [`is_blank`](#fn-is_blank)
  - [`Text.trim`](#fn-text-trim)
  - [`Text.repeat`](#fn-text-repeat)
  - [`Text.reversed`](#fn-text-reversed)
  - [`Text.upper`](#fn-text-upper)
  - [`Text.lower`](#fn-text-lower)
  - [`shift_letters`](#fn-shift_letters)
  - [`Text.width`](#fn-text-width)
  - [`code_width`](#fn-code_width)
  - [`Text.pad_left`](#fn-text-pad_left)
  - [`Text.pad_right`](#fn-text-pad_right)
  - [`Text.center`](#fn-text-center)
  - [`Text.to_int`](#fn-text-to_int)
  - [`read_digits`](#fn-read_digits)
  - [`Text.to_fix`](#fn-text-to_fix)
  - [`share_bits`](#fn-share_bits)

<a id="section-fn"></a>
## 函数

<a id="fn-text-codes"></a>
### `extern fn` `Text.codes`

每个字符的编号，按先后排列。

```fx
extern fn Text.codes(self: Text) -> [i32] pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`[i32]`

<a id="fn-text_from_codes"></a>
### `extern fn` `text_from_codes`

`codes` 的反面。不是合法字符编号的数换成 `�`。

```fx
extern fn text_from_codes(codes: [i32]) -> Text pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `codes` | 值 | `[i32]` | — |

- 返回：`Text`

<a id="fn-text-len"></a>
### `fn` `Text.len`

有几个字符。

```fx
fn Text.len(self: Text) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`i32`

<a id="fn-text-slice"></a>
### `fn` `Text.slice`

从第 `from` 个字符到第 `to` 个之前。超出两端的部分不算。

```fx
fn Text.slice(self: Text, from: i32, to: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `from` | 值 | `i32` | — |
| `to` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-piece"></a>
### `fn` `piece`

```fx
fn piece(codes: ref [i32], from: i32, to: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `codes` | `ref` | `[i32]` | — |
| `from` | 值 | `i32` | — |
| `to` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text-find"></a>
### `fn` `Text.find`

`part` 第一次出现在第几个字符；没有就是 `none`。空文本出现在开头。

```fx
fn Text.find(self: Text, part: Text) -> i32?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `part` | 值 | `Text` | — |

- 返回：`i32?`

<a id="fn-find_from"></a>
### `fn` `find_from`

```fx
fn find_from(codes: ref [i32], part: ref [i32], from: i32) -> i32?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `codes` | `ref` | `[i32]` | — |
| `part` | `ref` | `[i32]` | — |
| `from` | 值 | `i32` | — |

- 返回：`i32?`

<a id="fn-matches_at"></a>
### `fn` `matches_at`

```fx
fn matches_at(codes: ref [i32], part: ref [i32], at: i32) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `codes` | `ref` | `[i32]` | — |
| `part` | `ref` | `[i32]` | — |
| `at` | 值 | `i32` | — |

- 返回：`bool`

<a id="fn-text-starts_with"></a>
### `fn` `Text.starts_with`

```fx
fn Text.starts_with(self: Text, part: Text) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `part` | 值 | `Text` | — |

- 返回：`bool`

<a id="fn-text-ends_with"></a>
### `fn` `Text.ends_with`

```fx
fn Text.ends_with(self: Text, part: Text) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `part` | 值 | `Text` | — |

- 返回：`bool`

<a id="fn-text-split"></a>
### `fn` `Text.split`

在每个 `mark` 处断开，`mark` 本身不留：`"a,b,,c".split(",")` 有四段，第三段是空的。
`mark` 是空文本时，拆成一个个字符。

```fx
fn Text.split(self: Text, mark: Text) -> [Text]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `mark` | 值 | `Text` | — |

- 返回：`[Text]`

<a id="fn-array-join"></a>
### `fn` `Array.join`

用 `glue` 连起来：`["a", "b"].join("-")` 是 `a-b`。

```fx
fn Array.join(self: ref [Text], glue: Text) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[Text]` | — |
| `glue` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-text-replace"></a>
### `fn` `Text.replace`

把每一处 `old` 换成 `new`；`old` 是空文本时什么也不换。

```fx
fn Text.replace(self: Text, old: Text, new: Text) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `old` | 值 | `Text` | — |
| `new` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-is_blank"></a>
### `fn` `is_blank`

```fx
fn is_blank(code: i32) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `code` | 值 | `i32` | — |

- 返回：`bool`

<a id="fn-text-trim"></a>
### `fn` `Text.trim`

去掉两头的空白，中间的不动。

```fx
fn Text.trim(self: Text) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-text-repeat"></a>
### `fn` `Text.repeat`

重复 `times` 遍。

```fx
fn Text.repeat(self: Text, times: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `times` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text-reversed"></a>
### `fn` `Text.reversed`

倒过来。

```fx
fn Text.reversed(self: Text) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-text-upper"></a>
### `fn` `Text.upper`

英文字母换成大写或小写，其他字符不变。

```fx
fn Text.upper(self: Text) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-text-lower"></a>
### `fn` `Text.lower`

```fx
fn Text.lower(self: Text) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-shift_letters"></a>
### `fn` `shift_letters`

```fx
fn shift_letters(text: Text, first: i32, by: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |
| `first` | 值 | `i32` | — |
| `by` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text-width"></a>
### `fn` `Text.width`

在等宽字体里占几格：汉字、假名、全角符号和表情各占两格。

```fx
fn Text.width(self: Text) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`i32`

<a id="fn-code_width"></a>
### `fn` `code_width`

```fx
fn code_width(code: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `code` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-text-pad_left"></a>
### `fn` `Text.pad_left`

在左边补空格，补到 `width` 格宽；已经够宽的不变。数字靠右对齐用它。

```fx
fn Text.pad_left(self: Text, width: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `width` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text-pad_right"></a>
### `fn` `Text.pad_right`

在右边补。

```fx
fn Text.pad_right(self: Text, width: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `width` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text-center"></a>
### `fn` `Text.center`

两边都补，多出来的一格在右边。

```fx
fn Text.center(self: Text, width: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |
| `width` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text-to_int"></a>
### `fn` `Text.to_int`

读一个十进制整数，如 `"-42"`。多余的字符、空文本、超出 `i32` 的数都得 `none`。

```fx
fn Text.to_int(self: Text) -> i32?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`i32?`

<a id="fn-read_digits"></a>
### `fn` `read_digits`

读一串数字，至少一个；超过二十亿的不再往下算，结果仍然比任何 `i32` 大。

```fx
fn read_digits(codes: ref [i32], from: i32, to: i32) -> i64?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `codes` | `ref` | `[i32]` | — |
| `from` | 值 | `i32` | — |
| `to` | 值 | `i32` | — |

- 返回：`i64?`

<a id="fn-text-to_fix"></a>
### `fn` `Text.to_fix`

读一个小数，如 `"3.25"`、`"-0.5"`、`"7"`，取最近的定点数。放不下或者格式不对得 `none`。

```fx
fn Text.to_fix(self: Text) -> fix?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | `Text` | — |

- 返回：`fix?`

<a id="fn-share_bits"></a>
### `fn` `share_bits`

`above / below`（不超过 1）乘以 2 的 32 次方，取最近的整数。

```fx
fn share_bits(above: i64, below: i64) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `above` | 值 | `i64` | — |
| `below` | 值 | `i64` | — |

- 返回：`i64`
