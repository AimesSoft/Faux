# `std.shell`

域：`sim`

## 类型 `SaveSlot`

```fx
extern struct SaveSlot
```

## 类型 `SaveTicket`

针对某一个存档槽发的票。只能在 `with` 块里持有并往下传。

```fx
extern unique struct SaveTicket
```

## 类型 `WorldSnapshot`

```fx
extern struct WorldSnapshot
```

## 函数 `SaveSlot.custom`

```fx
extern fn SaveSlot.custom(path: Text) -> SaveSlot
```

## 函数 `save_ticket`

```fx
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
```

## 函数 `write_save`

发出存档请求。请求在帧提交之后由外壳履行；槽与票对不上则不履行。

```fx
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
```
