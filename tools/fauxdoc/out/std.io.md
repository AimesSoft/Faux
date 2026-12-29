# `std.io`

执行域：`sim`

## 目录

- [枚举](#section-enum)
  - [`Submission`](#enum-submission)
  - [`Completion`](#enum-completion)
- [函数](#section-fn)
  - [`read_file`](#fn-read_file)（`extern`）
  - [`write_file`](#fn-write_file)（`extern`）
  - [`tcp_exchange`](#fn-tcp_exchange)（`extern`）
  - [`unix_millis`](#fn-unix_millis)（`extern`）
  - [`poll_io`](#fn-poll_io)（`extern`）
  - [`cancel_io`](#fn-cancel_io)（`extern`）
  - [`pending_io`](#fn-pending_io)（`extern`）

<a id="section-enum"></a>
## 枚举

<a id="enum-submission"></a>
### `enum` `Submission`

```fx
enum Submission
```

#### 变体 `Ok`

- 负载：`i64`

```fx
Ok(i64)
```

#### 变体 `Error`

- 负载：`Text`

```fx
Error(Text)
```

<a id="enum-completion"></a>
### `enum` `Completion`

```fx
enum Completion
```

#### 变体 `Ok`

- 负载：`[i32]`

```fx
Ok([i32])
```

#### 变体 `Error`

- 负载：`Text`

```fx
Error(Text)
```

#### 变体 `Pending`

- 负载：`i64`

```fx
Pending(i64)
```

#### 变体 `Cancelled`

- 负载：`i64`

```fx
Cancelled(i64)
```

#### 变体 `Unknown`

- 负载：`i64`

```fx
Unknown(i64)
```

<a id="section-fn"></a>
## 函数

<a id="fn-read_file"></a>
### `extern fn` `read_file`

```fx
extern fn read_file(path: Text) -> Submission
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `path` | 值 | `Text` | — |

- 返回：[`Submission`](#enum-submission)

<a id="fn-write_file"></a>
### `extern fn` `write_file`

```fx
extern fn write_file(path: Text, data: [i32]) -> Submission
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `path` | 值 | `Text` | — |
| `data` | 值 | `[i32]` | — |

- 返回：[`Submission`](#enum-submission)

<a id="fn-tcp_exchange"></a>
### `extern fn` `tcp_exchange`

```fx
extern fn tcp_exchange(peer: Text, data: [i32], timeout_ms: i32) -> Submission
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `peer` | 值 | `Text` | — |
| `data` | 值 | `[i32]` | — |
| `timeout_ms` | 值 | `i32` | — |

- 返回：[`Submission`](#enum-submission)

<a id="fn-unix_millis"></a>
### `extern fn` `unix_millis`

```fx
extern fn unix_millis() -> Submission
```

- 外部声明：`extern`

- 返回：[`Submission`](#enum-submission)

<a id="fn-poll_io"></a>
### `extern fn` `poll_io`

```fx
extern fn poll_io(id: i64) -> Completion
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `i64` | — |

- 返回：[`Completion`](#enum-completion)

<a id="fn-cancel_io"></a>
### `extern fn` `cancel_io`

```fx
extern fn cancel_io(id: i64) -> Completion
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `i64` | — |

- 返回：[`Completion`](#enum-completion)

<a id="fn-pending_io"></a>
### `extern fn` `pending_io`

```fx
extern fn pending_io() -> [i64]
```

- 外部声明：`extern`

- 返回：`[i64]`
