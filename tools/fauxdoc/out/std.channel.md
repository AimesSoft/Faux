# `std.channel`

执行域：`sim`

## 目录

- [结构](#section-struct)
  - [`ChannelEvent`](#struct-channelevent)
- [唯一结构](#section-unique-struct)
  - [`ChannelTicket`](#unique-struct-channelticket)（`extern`）
- [函数](#section-fn)
  - [`channel_available`](#fn-channel_available)（`extern`）
  - [`channel_ticket`](#fn-channel_ticket)（`extern`）
  - [`send_message`](#fn-send_message)（`extern`）

<a id="section-struct"></a>
## 结构

<a id="struct-channelevent"></a>
### `struct` `ChannelEvent`

```fx
struct ChannelEvent
```

#### 字段 `peer`

- 类型：`i32`

```fx
peer: i32
```

#### 字段 `channel`

- 类型：`i32`

```fx
channel: i32
```

#### 字段 `sequence`

- 类型：`i64`

```fx
sequence: i64
```

#### 字段 `status`

- 类型：`i32`

```fx
status: i32
```

#### 字段 `data`

- 类型：`[u8]`

```fx
data: [u8]
```

<a id="section-unique-struct"></a>
## 唯一结构

<a id="unique-struct-channelticket"></a>
### `extern unique struct` `ChannelTicket`

- 外部声明：`extern unique struct`

```fx
extern unique struct ChannelTicket
```

<a id="section-fn"></a>
## 函数

<a id="fn-channel_available"></a>
### `extern fn` `channel_available`

```fx
extern fn channel_available(peer: i32, channel: i32) -> bool
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `peer` | 值 | `i32` | — |
| `channel` | 值 | `i32` | — |

- 返回：`bool`

<a id="fn-channel_ticket"></a>
### `extern fn` `channel_ticket`

```fx
extern fn channel_ticket(peer: i32, channel: i32) -> ChannelTicket
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `peer` | 值 | `i32` | — |
| `channel` | 值 | `i32` | — |

- 返回：[`ChannelTicket`](#unique-struct-channelticket)

<a id="fn-send_message"></a>
### `extern fn` `send_message`

```fx
extern fn send_message(ticket: own ChannelTicket, data: [u8])
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `ticket` | `own` | [`ChannelTicket`](#unique-struct-channelticket) | — |
| `data` | 值 | `[u8]` | — |
