# `std.assets`

执行域：`sim`

## 目录

- [结构](#section-struct)
  - [`TextAsset`](#struct-textasset)
  - [`ByteAsset`](#struct-byteasset)
- [函数](#section-fn)
  - [`pack_count`](#fn-pack_count)（`extern`）
  - [`pack_name`](#fn-pack_name)（`extern`）
  - [`pack_digest`](#fn-pack_digest)（`extern`）
  - [`path_count`](#fn-path_count)（`extern`）
  - [`pack_path`](#fn-pack_path)（`extern`）
  - [`asset_status`](#fn-asset_status)（`extern`）
  - [`asset_text`](#fn-asset_text)（`extern`）
  - [`asset_bytes`](#fn-asset_bytes)（`extern`）
  - [`read_text`](#fn-read_text)
  - [`read_bytes`](#fn-read_bytes)

<a id="section-struct"></a>
## 结构

<a id="struct-textasset"></a>
### `struct` `TextAsset`

```fx
struct TextAsset
```

#### 字段 `status`

- 类型：`i32`

```fx
status: i32
```

#### 字段 `text`

- 类型：`Text`

```fx
text: Text
```

<a id="struct-byteasset"></a>
### `struct` `ByteAsset`

```fx
struct ByteAsset
```

#### 字段 `status`

- 类型：`i32`

```fx
status: i32
```

#### 字段 `bytes`

- 类型：`[u8]`

```fx
bytes: [u8]
```

<a id="section-fn"></a>
## 函数

<a id="fn-pack_count"></a>
### `extern fn` `pack_count`

```fx
extern fn pack_count() -> i32
```

- 外部声明：`extern`

- 返回：`i32`

<a id="fn-pack_name"></a>
### `extern fn` `pack_name`

```fx
extern fn pack_name(pack: i32) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-pack_digest"></a>
### `extern fn` `pack_digest`

```fx
extern fn pack_digest(pack: i32) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-path_count"></a>
### `extern fn` `path_count`

```fx
extern fn path_count(pack: i32) -> i32
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-pack_path"></a>
### `extern fn` `pack_path`

```fx
extern fn pack_path(pack: i32, index: i32) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |
| `index` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-asset_status"></a>
### `extern fn` `asset_status`

```fx
extern fn asset_status(pack: i32, path: Text, utf8: bool) -> i32
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |
| `path` | 值 | `Text` | — |
| `utf8` | 值 | `bool` | — |

- 返回：`i32`

<a id="fn-asset_text"></a>
### `extern fn` `asset_text`

```fx
extern fn asset_text(pack: i32, path: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |
| `path` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-asset_bytes"></a>
### `extern fn` `asset_bytes`

```fx
extern fn asset_bytes(pack: i32, path: Text) -> [u8]
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |
| `path` | 值 | `Text` | — |

- 返回：`[u8]`

<a id="fn-read_text"></a>
### `fn` `read_text`

```fx
fn read_text(pack: i32, path: Text) -> TextAsset
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |
| `path` | 值 | `Text` | — |

- 返回：[`TextAsset`](#struct-textasset)

<a id="fn-read_bytes"></a>
### `fn` `read_bytes`

```fx
fn read_bytes(pack: i32, path: Text) -> ByteAsset
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `pack` | 值 | `i32` | — |
| `path` | 值 | `Text` | — |

- 返回：[`ByteAsset`](#struct-byteasset)
