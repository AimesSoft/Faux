# 标准库

本页列出 Faux 标准库中已定义的两个基础模块：`std.core` 与 `std.shell`。其中 `std.core` 自动引入到所有模块，`std.shell` 在使用前需要显式 `use`。

## `std.core`

`std.core` 由运行时提供实现，适用于各个计算域（`module std.core : any`）。

### 数值与比较

```fx
extern fn abs<T>(x: T) -> T
extern fn min<T>(a: T, b: T) -> T
extern fn max<T>(a: T, b: T) -> T
extern fn clamp<T>(x: T, low: T, high: T) -> T
extern fn floor(x: fix) -> fix
extern fn sin_turns(turns: fix) -> fix
extern fn cos_turns(turns: fix) -> fix
```

- `abs`、`min`、`max`、`clamp`：求绝对值、较小值、较大值，以及将数值限制在 `[low, high]` 区间内。
- `floor`：对 32.32 定点数向下取整。
- `sin_turns`、`cos_turns`：以“圈”为单位的正弦与余弦（`1.0` 代表一整圈）。在模拟域中，结果在所有平台上逐位一致。

### 文本格式化

```fx
extern fn format<T>(value: T, digits: i32 = 0) -> Text
```

- `format`：将数值转为文本；可选参数 `digits` 指定小数位数，默认为 `0`。

### 数组操作

```fx
extern fn Array.len<T>(self: ref [T]) -> u64
extern fn Array.first<T>(self: ref [T]) -> T?
extern fn Array.push<T>(self: inout [T], item: T)
```

- `Array.len`：返回数组当前元素个数。
- `Array.first`：返回数组的第一个元素；数组为空时返回 `none`。
- `Array.push`：在数组末尾追加一个元素。

## `std.shell`

`std.shell` 声明外壳向模拟域（`sim`）提供的系统服务。模组拿不到这里没有声明的外部系统能力。

### 类型

```fx
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
```

- `SaveSlot`：存档槽位标识。
- `SaveTicket`：外壳针对某一个存档槽签发的不可复制权限票据（`unique struct`），只能在 `with` 块内持有并通过 `own` / `move` 向下传递。
- `WorldSnapshot`：用于写入存档的世界状态快照。

### 存档操作

```fx
extern fn SaveSlot.custom(path: Text) -> SaveSlot
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
```

- `SaveSlot.custom`：构造指向自定义路径的存档槽位值。
- `save_ticket`：向外壳申请绑定到指定槽位的存档票据，需配合 `with` 语句使用。
- `write_save`：发出存档请求。请求在当前帧成功提交后由外壳履行；若槽位与票据绑定的授权不符，外壳拒绝履行。

接下来读什么：[编译器 `fauxc`](compiler.md)。
