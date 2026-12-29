# `std.tasks`

执行域：`sim`

## 目录

- [枚举](#section-enum)
  - [`Child`](#enum-child)
  - [`ChildResult`](#enum-childresult)
- [函数](#section-fn)
  - [`start_child`](#fn-start_child)（`extern`）
  - [`poll_child`](#fn-poll_child)（`extern`）
  - [`cancel_child`](#fn-cancel_child)（`extern`）
  - [`on_cancel`](#fn-on_cancel)（`extern`）
  - [`forget_child`](#fn-forget_child)（`extern`）

<a id="section-enum"></a>
## 枚举

<a id="enum-child"></a>
### `enum` `Child`

```fx
enum Child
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

<a id="enum-childresult"></a>
### `enum` `ChildResult`

```fx
enum ChildResult
```

#### 变体 `Pending`

- 负载：`i64`

```fx
Pending(i64)
```

#### 变体 `Done`

- 负载：`Text`

```fx
Done(Text)
```

#### 变体 `Failed`

- 负载：`Text`

```fx
Failed(Text)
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

<a id="fn-start_child"></a>
### `extern fn` `start_child`

```fx
extern fn start_child(entry: Text, arguments: Text) -> Child
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `entry` | 值 | `Text` | — |
| `arguments` | 值 | `Text` | — |

- 返回：[`Child`](#enum-child)

<a id="fn-poll_child"></a>
### `extern fn` `poll_child`

```fx
extern fn poll_child(id: i64) -> ChildResult
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `i64` | — |

- 返回：[`ChildResult`](#enum-childresult)

<a id="fn-cancel_child"></a>
### `extern fn` `cancel_child`

```fx
extern fn cancel_child(id: i64) -> bool
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `i64` | — |

- 返回：`bool`

<a id="fn-on_cancel"></a>
### `extern fn` `on_cancel`

```fx
extern fn on_cancel(entry: Text, arguments: Text) -> bool
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `entry` | 值 | `Text` | — |
| `arguments` | 值 | `Text` | — |

- 返回：`bool`

<a id="fn-forget_child"></a>
### `extern fn` `forget_child`

放弃一次领取权，可在子任务完成前调用。随本段提交，不取消任务或解除换版阻塞。
编号未知、结果已领取或已经放弃时返回 false。

```fx
extern fn forget_child(id: i64) -> bool
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `i64` | — |

- 返回：`bool`
