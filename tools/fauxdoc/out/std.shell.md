# `std.shell`

执行域：`sim`

## 目录

- [结构](#section-struct)
  - [`SaveSlot`](#struct-saveslot)（`extern`）
  - [`WorldSnapshot`](#struct-worldsnapshot)（`extern`）
- [唯一结构](#section-unique-struct)
  - [`SaveTicket`](#unique-struct-saveticket)（`extern`）
- [函数](#section-fn)
  - [`SaveSlot.custom`](#fn-saveslot-custom)（`extern`）
  - [`snapshot`](#fn-snapshot)（`extern`）
  - [`save_ticket`](#fn-save_ticket)（`extern`）
  - [`write_save`](#fn-write_save)（`extern`）

<a id="section-struct"></a>
## 结构

<a id="struct-saveslot"></a>
### `extern struct` `SaveSlot`

- 外部声明：`extern struct`

```fx
extern struct SaveSlot
```

<a id="struct-worldsnapshot"></a>
### `extern struct` `WorldSnapshot`

- 外部声明：`extern struct`

```fx
extern struct WorldSnapshot
```

<a id="section-unique-struct"></a>
## 唯一结构

<a id="unique-struct-saveticket"></a>
### `extern unique struct` `SaveTicket`

针对某一个存档槽发的票。只能在 `with` 块里持有并往下传。

- 外部声明：`extern unique struct`

```fx
extern unique struct SaveTicket
```

<a id="section-fn"></a>
## 函数

<a id="fn-saveslot-custom"></a>
### `extern fn` `SaveSlot.custom`

```fx
extern fn SaveSlot.custom(path: Text) -> SaveSlot
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `path` | 值 | `Text` | — |

- 返回：[`SaveSlot`](#struct-saveslot)

<a id="fn-snapshot"></a>
### `extern fn` `snapshot`

捕获可持久化的状态。模块级 transient var 不写入存档。

```fx
extern fn snapshot() -> WorldSnapshot
```

- 外部声明：`extern`

- 返回：[`WorldSnapshot`](#struct-worldsnapshot)

<a id="fn-save_ticket"></a>
### `extern fn` `save_ticket`

```fx
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `slot` | 值 | [`SaveSlot`](#struct-saveslot) | — |

- 返回：[`SaveTicket`](#unique-struct-saveticket)

<a id="fn-write_save"></a>
### `extern fn` `write_save`

发出存档请求。请求在帧提交之后由外壳履行；槽与票对不上则不履行。

```fx
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `ticket` | `own` | [`SaveTicket`](#unique-struct-saveticket) | — |
| `slot` | 值 | [`SaveSlot`](#struct-saveslot) | — |
| `state` | 值 | [`WorldSnapshot`](#struct-worldsnapshot) | — |
