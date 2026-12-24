# 标准库

本页列出 Faux 标准库（`std/`）中的全部三个模块：`std.core`、`std.game` 与 `std.shell`。其中 `std.core` 自动引入到所有模块，`std.game` 与 `std.shell` 在使用前需要显式 `use`。

绘制和输入接口不在标准库里，而是由各自外壳声明并提供（例如 `shell/wgpu/api/` 下的 `wgpu.gfx` 与 `wgpu.input` 属于 `wgpu` 外壳）。

## `std.core`

`std.core` 由运行时提供实现，适用于各个计算域（`module std.core : any`）。

### 类型下标接口

```fx
interface TypeIndex<T> {
    type Store: Index<Self>
    alias store: Store
}
```

- `TypeIndex<T>`：按类型 `T` 选定一个静态容器（关联位置 `alias store`），再以接收者作为下标键。详见 [类型下标与声明形式](../tour/type-index-and-forms.md)。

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

### 文本格式化与输出

```fx
extern fn format<T>(value: T, digits: i32 = 0) -> Text
extern fn print(line: Text)
```

- `format`：将数值转为文本；可选参数 `digits` 指定小数位数，默认为 `0`。
- `print`：发出一条文本输出请求。`print` 遵循外部请求的提交时机：
  - 在 `sim` 帧内调用时，不会立刻打印，而在当前帧成功提交之后交给外壳；若本帧触发故障回滚，该帧的 `print` 全部作废。
  - 在装载期（数据阶段和常量求值）调用时，在装载成功后交给外壳。
  - 在 `view` 系统内调用时，在该表现系统无故障完成后进入输出；若该表现系统出错，当帧输出丢弃。
  - 状态快照（`--dump`）和浏览器入口以 `output` 数组给出已提交的输出；`fauxc run` 会直接逐行打印这些输出（带 `--call f` 时也会打印 `f` 的返回值）。

```fx
module demo.print_ex : sim
use std.game.*

phase logic

system greet in logic {
    print("第 0 帧已提交：" + format(42))
}
```

运行 `fauxc run std/core.fx std/game.fx print_ex.fx --frames 1` 会在帧提交后打印 `第 0 帧已提交：42`。

### 数组操作

```fx
extern fn Array.len<T>(self: ref [T]) -> i32
extern fn Array.first<T>(self: ref [T]) -> T?
extern fn Array.push<T>(self: inout [T], item: T)
extern fn Array.pop<T>(self: inout [T]) -> T?
extern fn Array.clear<T>(self: inout [T])
extern fn Array.contains<T>(self: ref [T], item: T) -> bool
```

- `Array.len`：返回数组当前元素个数（`i32`）。
- `Array.first`：返回数组的第一个元素；数组为空时返回 `none`。
- `Array.push`：在数组末尾追加一个元素。
- `Array.pop`：移除并返回数组末尾元素；数组为空时返回 `none`。
- `Array.clear`：清空数组。
- `Array.contains`：检查数组中是否包含指定元素。

### 映射操作（`Map` 与 `OrderedMap`）

```fx
extern fn Map.has<K, V>(self: ref Map<K, V>, key: K) -> bool
extern fn Map.remove<K, V>(self: inout Map<K, V>, key: K) -> V?
extern fn Map.len<K, V>(self: ref Map<K, V>) -> i32

extern fn OrderedMap.has<K, V>(self: ref OrderedMap<K, V>, key: K) -> bool
extern fn OrderedMap.remove<K, V>(self: inout OrderedMap<K, V>, key: K) -> V?
extern fn OrderedMap.len<K, V>(self: ref OrderedMap<K, V>) -> i32
```

- `has(key)`：检查键是否存在。
- `remove(key)`：删除指定键并返回原值；键不存在时返回 `none`。
- `len()`：返回当前键值对数量（`i32`）。

### 集合操作（`Set`）

```fx
extern fn Set.insert<T>(self: inout Set<T>, item: T) -> bool
extern fn Set.remove<T>(self: inout Set<T>, item: T) -> bool
extern fn Set.has<T>(self: ref Set<T>, item: T) -> bool
extern fn Set.len<T>(self: ref Set<T>) -> i32
```

- `Set.insert`：插入元素；插入新项时返回 `true`，已有该项时返回 `false`。
- `Set.remove`：删除元素；删掉已有项时返回 `true`，不存在时返回 `false`。
- `Set.has`：检查元素是否在集合中。
- `Set.len`：返回当前元素数量（`i32`）。

## `std.game`

`std.game` 提供游戏框架的实体、组件、事件、查询以及 `phase` / `system` 声明形式（`module std.game : sim`），由标准运行器连接底层列存储、调度与出箱投递。使用它的模块需显式引入 `use std.game.*`（表现域模块也可以引入 `std.game` 以声明表现阶段与系统并只读查询状态与事件）。

### 实体、组件与事件

```fx
extern struct Entity
interface Component {}
interface Event {}

var components<T: Component>: Map<Entity, T> = Map()
impl<T: Component> TypeIndex<T> for Entity {
    type Store = Map<Entity, T>
    alias store = components<T>
}
```

- `Entity`：带逻辑出生身份的实体句柄。
- `Component`：组件标记接口。声明组件时写 `struct C { ... }` 与 `impl Component for C {}`。
- `Event`：事件标记接口。声明事件时写 `struct E { ... }` 与 `impl Event for E {}`。
- `components<T>` 与 `TypeIndex<T> for Entity`：每种组件对应一份独立存储，使 `id[C]`、`id[C]?`、`id[C] = value`、`alias` 与 `&` 直接映射到 `components<C>[id]`。
- 实体上还提供 `id.has::<C>()`（检查是否装有组件 `C`）与 `id.remove::<C>()`（移除组件 `C`）。

### 阶段与系统声明形式

```fx
struct Phase {
    after: [Id<Phases>]
    before: [Id<Phases>]
}
registry Phases: Phase
form phase for Phases {
    after: after
    before: before
}

struct System {
    run: sim fn()
    phase: Id<Phases>
    after: [Id<Systems>]
    before: [Id<Systems>]
}
registry Systems: System
form system for Systems {
    body: run
    in: phase
    after: after
    before: before
}
```

- `phase`：向 `Phases` 注册表登记帧阶段，支持 `after` 与 `before` 子句（列表项可加 `optional`）。
- `system`：生成同名函数并向 `Systems` 注册表登记每帧运行的系统，支持 `in`、`after` 与 `before` 子句（列表项可加 `optional`）。详见 [系统与阶段](../game/systems-and-phases.md)。

### 实体、事件、输入与查询操作

```fx
extern fn spawn() -> Entity
extern fn destroy(entity: Entity)
extern fn emit<T: Event>(value: T)
extern fn events<T: Event>() -> [T]
extern fn inputs<T>() -> [T]
extern fn query1<A: Component>()
extern fn query2<A: Component, B: Component>()
extern fn query3<A: Component, B: Component, C: Component>()
extern fn query4<A: Component, B: Component, C: Component, D: Component>()
extern fn pairs()
```

- `spawn(...)`：创建一个带零个或多个初始组件的实体并返回其 `Entity` 句柄。
- `destroy(entity)`：销毁指定实体。
- `emit(value)`：发出事件值并暂存到当前执行段的私有出箱，段结束或挂起后公开。
- `events::<T>()`：在 `for` 循环中读取当前可见的 `T` 类型事件只读副本。
- `inputs::<T>()`：在 `for` 循环中读取本帧外壳送入的 `T` 类型有序输入。
- `query1`～`query4`：按列数筛选并迭代实体与组件，类型参数支持 `C`（只读）、`&C`（可写位置）、`C?`（可选列）与 `not C`（排除列，计入列数但不占元组项）。详见 [查询](../game/queries.md)。
- `pairs(queryN::<...>())`：遍历查询结果中所有互异的实体对。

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
- `WorldSnapshot`：用于写入存档的会话状态快照。

### 快照与存档操作

```fx
extern fn SaveSlot.custom(path: Text) -> SaveSlot
extern fn snapshot() -> WorldSnapshot
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
```

- `SaveSlot.custom`：构造指向自定义路径的存档槽位值。
- `snapshot`：取下当前的全部会话状态，返回 `WorldSnapshot` 供存档使用。
- `save_ticket`：向外壳申请绑定到指定槽位的存档票据，需配合 `with` 语句使用。
- `write_save`：发出存档请求。请求在当前帧成功提交后由外壳履行；若槽位与票据绑定的授权不符，外壳拒绝履行。

接下来读什么：[编译器 `fauxc`](compiler.md)。
