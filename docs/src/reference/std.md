# 标准库

标准库放在 `std/` 里，每个文件是一个模块。`std.core` 自动引入到所有模块，其余模块写一行 `use` 即可使用（例如 `use std.random.*`）。`fauxc` 等工具会按源码里的 `use` 自动补上用到的标准库模块及其依赖，命令行不必列出 `std/` 下的文件；没有用到的模块不会装载，也不参与编译。如果命令行显式传入了某个标准库模块文件，则以传入的文件为准。

`std.assets`、`std.channel` 和 `std.shell` 声明宿主接口。是否能使用这些接口取决于宿主提供的服务。`shell/wgpu` 的窗口输入、绘制和声音接口在 [api 目录](https://github.com/AimesSoft/Faux/tree/main/shell/wgpu/api) 中声明。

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

运行 `fauxc run print_ex.fx --frames 1` 会在帧提交后打印 `第 0 帧已提交：42`。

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

## `std.assets`

`shell/wgpu` 用 `--pack base=./data --pack extra=./overrides` 挂载两个只读目录。`--call` 指定的初始化函数可以读取固定内容。宿主按参数顺序分配从 0 开始的包号，同名路径分别保留。应用决定如何合并数据。

| 函数 | 返回值 |
| --- | --- |
| `pack_count()` | 包数 |
| `pack_name(i)`、`pack_digest(i)` | 包名、内容的 SHA-256 摘要 |
| `path_count(i)`、`pack_path(i, j)` | 文件数、按 UTF-8 字节序排列的第 j 个相对路径 |
| `read_text(i, path)` | `TextAsset`，含 `status` 和 `text` |
| `read_bytes(i, path)` | `ByteAsset`，含 `status` 和 `bytes` |

`status` 为 0 时读取成功。1 表示未找到，2 表示路径非法，3 表示文本编码错误，4 表示已离开初始化阶段。失败时返回空文本或空数组。路径用 `/` 分隔，不能包含空段、`.`、`..`、反斜线或盘符。目录中不能有符号链接。

## `std.channel`

在 `shell/wgpu` 中，宿主用 `Port::pair` 建立两个会话间的内存频道。默认没有可用的发送端点。

```fx
if channel_available(2, 7) {
    with t = channel_ticket(2, 7) {
        send_message(move t, [1, 2, 3])
    }
}
```

`ChannelTicket` 只能在 `with` 块中持有。整步成功提交后，宿主才按请求顺序发送。单条载荷上限为 65,536 字节。

用 `inputs::<ChannelEvent>()` 接收输入。每个事件包含对端 `peer`、频道 `channel`、接收序号 `sequence`、状态 `status` 和字节数组 `data`。序号在接收端从 1 递增。状态 0 表示收到消息，1 表示消息过长，2 表示未授权，3 表示对端队列已满，4 表示断开。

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
- `snapshot` 返回可写入存档的 `WorldSnapshot`，跳过 [`transient var`](../tour/module-state.md#临时状态)。
- `save_ticket`：向外壳申请绑定到指定槽位的存档票据，需配合 `with` 语句使用。
- `write_save`：发出存档请求。请求在当前帧成功提交后由外壳履行；若槽位与票据绑定的授权不符，外壳拒绝履行。

## 用 Faux 写的模块

下面二十二个模块都声明在 `: any` 域，可以在所有计算域里使用。涉及小数的计算一律用定点数（`fix`），结果在各平台上逐位相同。每节只列出最常用的类型与函数，完整实现和逐项注释请直接查看 `std/` 下对应的 `.fx` 源文件。

| 模块 | 用途 |
| :--- | :--- |
| [`std.bits`](#stdbits) | 整数的逐位运算，以及定点数与底层 64 位整数的互换 |
| [`std.math`](#stdmath) | 整数取整除法、平方根、次幂、指数与对数、插值与角度 |
| [`std.list`](#stdlist) | 数组的构造、查找、映射、筛选、折叠、切片、稳定排序与二分查找 |
| [`std.text`](#stdtext) | 按 Unicode 码点计数的文本切片、查找、分割、连接、对齐与解析数字 |
| [`std.hash`](#stdhash) | 整数、坐标与文本的确定性 32 位散列 |
| [`std.stats`](#stdstats) | 数组与流式数据的均值、方差、标准差、分位数与直方图 |
| [`std.vec`](#stdvec) | 二维与三维的定点数向量（`Vec2`、`Vec3`）和整数格点（`Int2`、`Int3`） |
| [`std.random`](#stdrandom) | 由种子决定的随机数、按权重挑项、洗牌、抽签袋与骰子 |
| [`std.noise`](#stdnoise) | 二维与三维的值噪声、梯度噪声、分形叠加、山脊与细胞噪声 |
| [`std.grid`](#stdgrid) | 平面格子的坐标与下标换算、邻格与栅格直线 |
| [`std.collections`](#stdcollections) | 优先队列（小根堆）、环形队列与并查集 |
| [`std.path`](#stdpath) | 广度优先灌水、连通区域编号、带权寻路与对称视野 |
| [`std.voxel`](#stdvoxel) | 方块世界的区块换算、坐标打包、整数盒子、视线步进与轴向碰撞 |
| [`std.worldgen`](#stdworldgen) | 洞穴、迷宫、岛屿高度图与均匀撒点 |
| [`std.names`](#stdnames) | 按音节规则拼名字，或从样例列表学习并生成新名字 |
| [`std.motion`](#stdmotion) | 缓动曲线、补间、隐式弹簧、指数追随、冷却与节拍 |
| [`std.rig`](#stdrig) | 骨骼朝向与位置、两节肢体弯折、骨骼对齐与蒙皮矩阵 |
| [`std.cloth`](#stdcloth) | 挂在骨骼上的飘带与布料模拟、身体避让与缝合 |
| [`std.color`](#stdcolor) | 定点数 RGB 与 HSV 互转、十六进制读写、混合、染色与渐变 |
| [`std.canvas`](#stdcanvas) | 字符画布、绘图原语、进度条、小型折线图与对齐表格 |
| [`std.machine`](#stdmachine) | 用规则表描述的有限状态机与可达状态分析 |
| [`std.toys`](#stdtoys) | 生命游戏、一维元胞自动机、字符重写系统与海龟作图 |

### `std.bits`

提供全部有符号与无符号整数（实现 `Bits` 接口）的逐位运算，以及定点数 `fix` 与其底层 `i64`（即乘以 2 的 32 次方）之间的互换。这些函数由运行时提供，对全部输入均有定义且不会故障。

- `extern fn bit_and<T: Bits>(a: T, b: T) -> T`：逐位与；负数按二进制补码处理，结果总在原类型范围内。
- `extern fn bit_or<T: Bits>(a: T, b: T) -> T`：逐位或。
- `extern fn bit_xor<T: Bits>(a: T, b: T) -> T`：逐位异或。
- `extern fn fix_to_bits(x: fix) -> i64`：取出 `fix` 底层的 64 位整数表示。
- `extern fn fix_from_bits(bits: i64) -> fix`：按底层 64 位整数还原为 `fix`。

```fx
module demo.bits_ex : any
use std.bits.*

fn main() {
    let flags = bit_or(1, 4)
    let bits = fix_to_bits(1.5)
    print(format(bit_and(flags, 5)) + ", " + format(fix_from_bits(bits >> 1), 2))
}
```

运行 `fauxc run bits_ex.fx --call demo.bits_ex.main --frames 0` 输出 `5, 0.75`。

### `std.math`

提供整数与定点数的常用数学函数。角度一律以“圈”为单位：`0.25` 表示直角，`1.0` 是一整圈。

- `fn div_floor(a: i32, b: i32) -> i32`：向下取整的整数除法，`div_floor(-7, 2)` 为 `-4`；适合格子坐标换算。
- `fn wrap(a: i32, n: i32) -> i32`：总落在 `0..n` 里的余数，`wrap(-1, 8)` 为 `7`；`n` 应为正数。
- `fn cell_of(x: fix) -> i32`：向下取整到所在整数格，区别于向零取整的 `i32(x)`。
- `fn ceil(x: fix) -> fix`、`fn round(x: fix) -> fix`、`fn fract(x: fix) -> fix`：向上取整、四舍五入与小数部分。
- `fn lerp(a: fix, b: fix, t: fix) -> fix`、`fn unlerp(a: fix, b: fix, x: fix) -> fix`、`fn smoothstep(low: fix, high: fix, x: fix) -> fix`：线性插值、反插值与平滑过渡。
- `fn sqrt(x: fix) -> fix`、`fn pow(x: fix, times: i32) -> fix`、`fn exp2(x: fix) -> fix`、`fn log2(x: fix) -> fix`：平方根、整数次幂、以 2 为底的指数与对数。
- `fn angle_of(x: fix, y: fix) -> fix`、`fn turn_between(from: fix, to: fix) -> fix`：向量方向角（范围 `(-0.5, 0.5]` 圈）与两角之间的最短转角。

```fx
module demo.math_ex : any
use std.math.*

fn main() {
    let step = div_floor(-7, 2)
    let mid = lerp(10.0, 20.0, 0.25)
    let deg = angle_of(0.0, 1.0)
    print(format(step) + ", " + format(mid, 2) + ", " + format(sqrt(2.0), 3) + ", " + format(deg, 2))
}
```

运行 `fauxc run math_ex.fx --call demo.math_ex.main --frames 0` 输出 `-4, 12.50, 1.414, 0.25`。

### `std.list`

扩展数组的常用构造与方法。命名呈动词形式的（如 `sort`、`reverse`、`swap_remove`）通过 `inout` 就地修改原数组，其余返回新数组或统计结果。

- `fn numbers(low: i32, high: i32) -> [i32]`、`fn filled<T>(count: i32, item: T) -> [T]`：构造连续整数数组或定长重复数组。
- `fn Array.find<T>(self: ref [T], good: fn(T) -> bool) -> i32?`、`fn Array.best<T, S>(self: ref [T], score: fn(T) -> S) -> i32?`：按条件找首个下标，或找得分最高的下标。
- `fn Array.any<T>(self: ref [T], good: fn(T) -> bool) -> bool`、`fn Array.all<T>(self: ref [T], good: fn(T) -> bool) -> bool`、`fn Array.count<T>(self: ref [T], good: fn(T) -> bool) -> i32`：存在性、全称判断与计数。
- `fn Array.map<T, U>(self: ref [T], f: fn(T) -> U) -> [U]`、`fn Array.filter<T>(self: ref [T], keep: fn(T) -> bool) -> [T]`、`fn Array.fold<T, A>(self: ref [T], first: A, step: fn(A, T) -> A) -> A`：映射、筛选与折叠。
- `fn Array.slice<T>(self: ref [T], from: i32, to: i32) -> [T]`、`fn Array.unique<T>(self: ref [T]) -> [T]`：截段（越界按边界截断）与保序去重。
- `fn Array.sort<T>(self: inout [T])`、`fn Array.sort_by<T>(self: inout [T], before: fn(T, T) -> bool)`：稳定的归并排序。
- `fn Array.lower_bound<T>(self: ref [T], item: T) -> i32`：在已升序数组中二分查找第一个不小于 `item` 的位置。
- `fn Array.reverse<T>(self: inout [T])`、`fn Array.swap_remove<T>(self: inout [T], at: i32) -> T`：就地翻转，或用末项补位来常数时间移除元素。

```fx
module demo.list_ex : any
use std.list.*

fn main() {
    var xs = [5, 2, 8, 2, 1]
    xs.sort()
    let big = xs.filter(fn(x: i32) { x >= 2 }).unique()
    let sum = big.fold(0, fn(acc: i32, x: i32) { acc + x })
    print(format(big.len()) + ", " + format(sum) + ", " + format(xs.lower_bound(5)))
}
```

运行 `fauxc run list_ex.fx --call demo.list_ex.main --frames 0` 输出 `3, 15, 3`。

### `std.text`

按字符（Unicode 码点）操作文本，例如 `"潮汐".len()` 为 `2`。底层的 `Text.codes` 与 `text_from_codes` 由运行时提供，其余方法均基于码点数组写成；需要反复按位置读取字符时，可先取出 `codes()` 在数组上处理。

- `extern fn Text.codes(self: Text) -> [i32]`、`extern fn text_from_codes(codes: [i32]) -> Text`：文本与 Unicode 码点数组互转；非法码点会替换为替代字符 `U+FFFD`。
- `fn Text.len(self: Text) -> i32`、`fn Text.slice(self: Text, from: i32, to: i32) -> Text`：字符数与切片。
- `fn Text.find(self: Text, part: Text) -> i32?`、`fn Text.starts_with(self: Text, part: Text) -> bool`、`fn Text.ends_with(self: Text, part: Text) -> bool`：查找子串与前后缀判断。
- `fn Text.split(self: Text, mark: Text) -> [Text]`、`fn Array.join(self: ref [Text], glue: Text) -> Text`、`fn Text.replace(self: Text, old: Text, new: Text) -> Text`：分割、连接与替换。
- `fn Text.trim(self: Text) -> Text`、`fn Text.upper(self: Text) -> Text`、`fn Text.lower(self: Text) -> Text`、`fn Text.repeat(self: Text, times: i32) -> Text`：去首尾空白、英文字母大小写转换与重复。
- `fn Text.width(self: Text) -> i32`、`fn Text.pad_left(self: Text, width: i32) -> Text`、`fn Text.pad_right(self: Text, width: i32) -> Text`、`fn Text.center(self: Text, width: i32) -> Text`：等宽显示宽度（汉字与全角符号计两格）与补空格对齐。
- `fn Text.to_int(self: Text) -> i32?`、`fn Text.to_fix(self: Text) -> fix?`：解析十进制整数与小数，格式不合法或越界返回 `none`。

```fx
module demo.text_ex : any
use std.text.*

fn main() {
    let raw = "  潮汐, 42, 3.5  "
    let parts = raw.trim().split(",")
    let n = parts[1].trim().to_int() ?? 0
    let x = parts[2].trim().to_fix() ?? 0.0
    print(parts[0] + " 字数=" + format(parts[0].len()) + " 宽度=" + format(parts[0].width())
        + " 合计=" + format(fix(n) + x, 1))
}
```

运行 `fauxc run text_ex.fx --call demo.text_ex.main --frames 0` 输出 `潮汐 字数=2 宽度=4 合计=45.5`。

### `std.hash`

把整数、坐标或文本确定性地打散为 `0..4294967296` 范围内的 32 位散列值（存放在 `i64` 中）。相同种子与输入永远得到相同结果，适合按坐标直接生成地形或事件，不依赖访问次序。

- `fn seeded(seed: i32) -> i64`、`fn mix(state: i64, value: i64) -> i64`、`fn finish(state: i64) -> i64`：流式散列三步接口，可依次揉入任意多个数。
- `fn hash(seed: i32, x: i32) -> i64`、`fn hash2(seed: i32, x: i32, y: i32) -> i64`、`fn hash3(seed: i32, x: i32, y: i32, z: i32) -> i64`：一维至三维整数坐标散列。
- `fn hash_text(seed: i32, text: Text) -> i64`、`fn seed_from(text: Text) -> i32`：文本散列，以及将名称转为随机种子。
- `fn fraction(hashed: i64) -> fix`：把 32 位散列值映射为 `[0, 1)` 区间内的定点数。

```fx
module demo.hash_ex : any
use std.hash.*

fn main() {
    let seed = seed_from("北岸")
    let h = hash2(seed, 3, 7)
    print(format(seed) + ", " + format(fraction(h), 4))
}
```

运行 `fauxc run hash_ex.fx --call demo.hash_ex.main --frames 0` 输出 `1297669941, 0.8495`。

### `std.stats`

计算定点数数组的汇总统计，并提供不保留历史样本的增量统计结构 `Tally`。空数组的各项统计结果均为 `0.0`。

- `fn total(xs: ref [fix]) -> fix`、`fn mean(xs: ref [fix]) -> fix`、`fn variance(xs: ref [fix]) -> fix`、`fn deviation(xs: ref [fix]) -> fix`：总和、平均数、方差与标准差。
- `fn quantile(xs: ref [fix], share: fix) -> fix`：按比例 `share`（0 到 1）取分位数，例如 `0.5` 为中位数。
- `fn histogram(xs: ref [fix], low: fix, high: fix, bins: i32) -> [i32]`：把区间均分为 `bins` 份并统计落入每份的个数。
- `struct Tally { count: i32 = 0, mean: fix = 0.0, spread: fix = 0.0, low: fix = 0.0, high: fix = 0.0 }`、`fn tally() -> Tally`、`fn Tally.add(self: inout Tally, x: fix)`、`fn Tally.deviation(self: ref Tally) -> fix`：边收数据边更新计数、最值、均值与标准差。

```fx
module demo.stats_ex : any
use std.stats.*

fn main() {
    let samples: [fix] = [10.0, 12.0, 14.0, 20.0, 24.0]
    var t = tally()
    for x in samples { t.add(x) }
    print("平均=" + format(mean(&samples), 1)
        + " 中位=" + format(quantile(&samples, 0.5), 1)
        + " 标准差=" + format(t.deviation(), 2))
}
```

运行 `fauxc run stats_ex.fx --call demo.stats_ex.main --frames 0` 输出 `平均=16.0 中位=14.0 标准差=5.22`。

### `std.vec`

提供二维与三维的定点数向量（`Vec2`、`Vec3`）和整数坐标（`Int2`、`Int3`）。求长度与归一化时先按最大分量缩放，大坐标也不易越界。

- `struct Vec2 { x: fix, y: fix }`、`struct Vec3 { x: fix, y: fix, z: fix }`、`struct Int2 { x: i32, y: i32 }`、`struct Int3 { x: i32, y: i32, z: i32 }`：配套构造函数为 `vec2`、`vec3`、`int2`、`int3`。
- `fn Vec2.plus(self: Vec2, other: Vec2) -> Vec2`、`minus`、`times`、`dot`、`cross`、`length`、`distance`、`normalized`、`lerp`：`Vec2` 与 `Vec3` 均提供全套运算。
- `fn Vec2.rotated(self: Vec2, turns: fix) -> Vec2`、`fn Vec2.angle(self: Vec2) -> fix`、`fn Vec2.cell(self: Vec2) -> Int2`：按圈旋转、求方向角与取所在格子。
- `fn facing(yaw: fix, pitch: fix) -> Vec3`：按水平转角与俯仰角（y 轴朝上）生成三维视线方向。
- `fn Int2.steps(self: Int2, other: Int2) -> i32`、`fn Int2.king_steps(self: Int2, other: Int2) -> i32`、`fn Int2.center(self: Int2) -> Vec2`：曼哈顿距离、切比雪夫距离与格中心点（`Int3` 亦提供 `steps` 与 `center`）。

```fx
module demo.vec_ex : any
use std.vec.*

fn main() {
    let a = vec2(3.0, 4.0)
    let turned = vec2(1.0, 0.0).rotated(0.25)
    let steps = int2(0, 0).steps(int2(3, -2))
    print(format(a.length(), 1) + ", (" + format(turned.x, 1) + "," + format(turned.y, 1) + "), " + format(steps))
}
```

运行 `fauxc run vec_ex.fx --call demo.vec_ex.main --frames 0` 输出 `5.0, (0.0,1.0), 5`。

### `std.random`

由种子完全决定的伪随机数、集合抽取、不放回抽签袋与骰子表达式。`Rng` 是普通值，放进模块状态（`var`）就自动随帧提交、回滚与存档；不同子系统可用 `fork` 分出互不干扰的分支。

- `struct Rng { seed: i32, drawn: i64 = 0 }`、`fn rng(seed: i32) -> Rng`、`fn Rng.fork(self: ref Rng, label: Text) -> Rng`：创建或按标签分叉随机数流。
- `fn Rng.below(self: inout Rng, n: i32) -> i32`、`fn Rng.between(self: inout Rng, low: i32, high: i32) -> i32`：生成 `[0, n)` 或 `[low, high]` 内的随机整数。
- `fn Rng.unit(self: inout Rng) -> fix`、`fn Rng.within(self: inout Rng, low: fix, high: fix) -> fix`、`fn Rng.chance(self: inout Rng, share: fix) -> bool`、`fn Rng.normal(self: inout Rng, middle: fix, spread: fix) -> fix`：均匀小数、概率判定与正态分布。
- `fn Array.pick<T>(self: ref [T], r: inout Rng) -> T?`、`fn Array.weighted(self: ref [i32], r: inout Rng) -> i32?`、`fn Array.shuffle<T>(self: inout [T], r: inout Rng)`、`fn Array.sample<T>(self: ref [T], r: inout Rng, count: i32) -> [T]`：等权挑一项、按权重挑下标、就地洗牌与不重复抽样。
- `struct Bag { counts: [i32], rest: [i32] }`、`fn bag(counts: [i32]) -> Bag`、`fn Bag.draw(self: inout Bag, r: inout Rng) -> i32?`：按配额装袋，抽空自动补满。
- `fn dice(text: Text) -> Dice?`、`fn Rng.roll(self: inout Rng, dice: Dice) -> i32`：解析并掷出如 `"d20"`、`"3d6+2"`、`"4d6k3"`、`"2d8-1"` 的骰子写法。

```fx
module demo.random_ex : any
use std.random.*

fn main() {
    var r = rng(7)
    if let kind = dice("3d6+2") { print("掷出 " + format(r.roll(kind))) }
    print(["麦酒", "苹果汁", "热汤"].pick(&r) ?? "打烊了")
}
```

运行 `fauxc run random_ex.fx --call demo.random_ex.main --frames 0` 输出两行：`掷出 11` 与 `苹果汁`。

### `std.noise`

提供连续、可按任意坐标直接求值的二维与三维程序化噪声，用于地形、洞穴、云层与群系划分。坐标每走 `1.0` 大约起伏一次，使用时通常先把世界坐标乘以较小的频率系数。

- `fn value2(seed: i32, x: fix, y: fix) -> fix`、`fn value3(seed: i32, x: fix, y: fix, z: fix) -> fix`：二维与三维值噪声，范围 `[-1, 1)`，计算便宜。
- `fn gradient2(seed: i32, x: fix, y: fix) -> fix`、`fn gradient3(seed: i32, x: fix, y: fix, z: fix) -> fix`：二维与三维梯度噪声，范围 `[-1, 1]`，起伏更匀称。
- `fn fractal2(seed: i32, x: fix, y: fix, octaves: i32) -> fix`、`fn fractal3(seed: i32, x: fix, y: fix, z: fix, octaves: i32) -> fix`：多层梯度噪声分形叠加，每层频率翻倍、权重减半。
- `fn ridged2(seed: i32, x: fix, y: fix, octaves: i32) -> fix`：山脊噪声，范围 `[0, 1]`，接近 `1` 处形成山梁。
- `struct Cellular { near: fix, next: fix, id: i64 }`、`fn cellular2(seed: i32, x: fix, y: fix) -> Cellular`：二维细胞噪声，给出到最近与次近特征点的距离及所属格散列，`next - near` 接近 `0` 处为区域交界。

```fx
module demo.noise_ex : any
use std.noise.*

fn main() {
    let h = fractal2(42, 0.6, 0.8, 4)
    let r = ridged2(42, 0.6, 0.8, 3)
    let c = cellular2(42, 1.4, 2.2)
    print(format(h, 3) + ", " + format(r, 3) + ", 边距=" + format(c.next - c.near, 3))
}
```

运行 `fauxc run noise_ex.fx --call demo.noise_ex.main --frames 0` 输出 `-0.168, 0.626, 边距=0.468`。

### `std.grid`

配合一维平铺数组使用平面格子地图：`Area` 只保存宽高，负责坐标与下标换算以及界内邻格遍历。

- `struct Area { w: i32, h: i32 }`：平面区域尺寸。
- `fn Area.count(self: Area) -> i32`、`fn Area.has(self: Area, x: i32, y: i32) -> bool`：总格数与越界判断。
- `fn Area.index(self: Area, x: i32, y: i32) -> i32`、`fn Area.at(self: Area, index: i32) -> Int2`：二维坐标与一维下标互转。
- `fn four_ways() -> [Int2]`、`fn eight_ways() -> [Int2]`、`fn Area.near(self: Area, index: i32, ways: ref [Int2]) -> [i32]`：四方向、八方向偏移，以及返回界内相邻格下标。
- `fn line(from: Int2, to: Int2) -> [Int2]`：两点之间直线经过的格子序列（含两端）。

```fx
module demo.grid_ex : any
use std.grid.*
use std.vec.*

fn main() {
    let area = Area { w: 5, h: 4 }
    let ways = four_ways()
    let neighbors = area.near(area.index(0, 0), &ways)
    let cells = line(int2(0, 0), int2(4, 2))
    print("邻格=" + format(neighbors.len()) + " 直线格数=" + format(cells.len()))
}
```

运行 `fauxc run grid_ex.fx --call demo.grid_ex.main --frames 0` 输出 `邻格=2 直线格数=5`。

### `std.collections`

提供优先队列、环形队列与并查集。因为 Faux 目前没有泛型结构体，环形队列只负责管理槽位次序，实际元素放在调用方自己的数组里；优先队列则直接作为 `[(i32, T)]` 数组上的方法提供。

- `fn Array.heap_push<T>(self: inout [(i32, T)], priority: i32, item: T)`、`fn Array.heap_pop<T>(self: inout [(i32, T)]) -> (i32, T)?`：小根堆入队与弹出优先级最小的一项。
- `struct Ring { size: i32, head: i32 = 0, count: i32 = 0 }`、`fn ring(size: i32) -> Ring`、`fn Ring.slot(self: Ring, i: i32) -> i32`：定长环形缓冲（兼作双端队列），配套 `push_back`、`push_front`、`pop_front`、`pop_back` 与 `is_full`。
- `struct Groups { above: [i32], sizes: [i32], count: i32 }`、`fn groups(count: i32) -> Groups`、`fn Groups.join(self: inout Groups, a: i32, b: i32) -> bool`、`fn Groups.same(self: inout Groups, a: i32, b: i32) -> bool`、`fn Groups.leader(self: inout Groups, i: i32) -> i32`、`fn Groups.size_of(self: inout Groups, i: i32) -> i32`：按大小合并且路径压缩的并查集。

```fx
module demo.collections_ex : any
use std.collections.*

fn main() {
    var jobs: [(i32, Text)] = []
    jobs.heap_push(3, "晚")
    jobs.heap_push(1, "先")
    jobs.heap_push(2, "中")
    var out = ""
    while let (_, name) = jobs.heap_pop() { out = out + name }

    var g = groups(4)
    g.join(0, 1)
    g.join(1, 2)
    print(out + " 同组=" + (if g.same(0, 2) { "是" } else { "否" }) + " 组数=" + format(g.count))
}
```

运行 `fauxc run collections_ex.fx --call demo.collections_ex.main --frames 0` 输出 `先中晚 同组=是 组数=2`。

### `std.path`

在 `std.grid.Area` 平面格子上做灌水距离场、连通区域划分、带权最短路径与对称阴影投射视野。

- `fn flood(area: Area, open: ref [bool], from: i32) -> [i32]`：从 `from` 出发四方向走到每一格的最少步数，不可达为 `-1`。
- `fn downhill(area: Area, steps: ref [i32], from: i32) -> i32`：沿 `flood` 距离场向起点走一步，适合大批单位共享一张流场。
- `fn regions(area: Area, open: ref [bool]) -> [i32]`：为每个四连通空地区域从 `0` 起依次编号，阻挡格为 `-1`。
- `fn find_path(area: Area, cost: ref [i32], from: i32, to: i32) -> [i32]`：A* 寻路，返回含起终点的下标路径，无路时为空数组；`cost[i] <= 0` 表示不可通行。
- `fn sight(area: Area, clear: ref [bool], from: i32, radius: i32) -> [bool]`：计算半径 `radius` 内的对称视野，阻挡格自身可见、其后不可见。

```fx
module demo.path_ex : any
use std.grid.*
use std.list.*
use std.path.*

fn main() {
    let area = Area { w: 5, h: 3 }
    var open = filled(area.count(), true)
    open[area.index(2, 0)] = false
    open[area.index(2, 1)] = false
    let cost = open.map(fn(ok: bool) { if ok { 1 } else { 0 } })
    let way = find_path(area, &cost, area.index(0, 0), area.index(4, 0))
    let seen = sight(area, &open, area.index(0, 0), 4)
    print("步数=" + format(way.len() - 1) + " 可见格=" + format(seen.count(fn(v: bool) { v })))
}
```

运行 `fauxc run path_ex.fx --call demo.path_ex.main --frames 0` 输出 `步数=8 可见格=9`。

### `std.voxel`

面向三维方块世界的几何与碰撞工具，涵盖 16×16×16 区块换算、21 位三坐标打包、半开整数盒、体素视线步进（DDA）以及轴分离滑动碰撞。

- `fn chunk_of(block: Int3) -> Int3`、`fn chunk_origin(chunk: Int3) -> Int3`、`fn chunk_slot(block: Int3) -> i32`：方块坐标、所属区块坐标与块内下标（`0..4096`）互换。
- `fn pack(at: Int3) -> i64`、`fn unpack(packed: i64) -> Int3`：把三个 21 位有符号坐标压成一个 `i64` 用作键或排序。
- `struct Box { low: Int3, high: Int3 }`：左闭右开整数盒，提供 `size`、`has`、`is_empty`、`meet`、`overlaps`。
- `struct Ray`、`fn ray(origin: Vec3, direction: Vec3) -> Ray`、`fn Ray.advance(self: inout Ray)`：逐个穿过射线经过的方块，`block` 为当前方块、`face` 为命中面法向、`distance` 为当前距离。
- `struct Body { low: Vec3, high: Vec3 }`、`fn body(feet: Vec3, width: fix, height: fix) -> Body`、`fn block_body(at: Int3) -> Body`、`fn Body.blocks(self: Body, by: Vec3) -> Box`、`fn Body.clip_x(self: Body, wall: Body, by: fix) -> fix`（以及 `clip_y`、`clip_z`）：计算移动可能扫过的方块范围，并按 y、x、z 分轴裁剪移动量。

```fx
module demo.voxel_ex : any
use std.vec.*
use std.voxel.*

fn main() {
    let b = int3(-1, 5, 17)
    let c = chunk_of(b)
    var r = ray(vec3(0.5, 0.5, 0.5), vec3(1.0, 0.0, 0.0))
    for _ in 0..3 { r.advance() }
    let player = body(vec3(0.5, 1.0, 0.5), 0.6, 1.8)
    let floor_blk = block_body(int3(0, 0, 0))
    let fall = player.clip_y(floor_blk, -2.0)
    print("区块=(" + format(c.x) + "," + format(c.y) + "," + format(c.z) + ") 命中x="
        + format(r.block.x) + " 落距=" + format(fall, 1))
}
```

运行 `fauxc run voxel_ex.fx --call demo.voxel_ex.main --frames 0` 输出 `区块=(-1,0,1) 命中x=3 落距=0.0`。

### `std.worldgen`

按种子生成洞穴、迷宫、岛屿高度图以及泊松盘均匀撒点，所有结果完全由种子决定。

- `fn cave(seed: i32, area: Area, rock: fix) -> [bool]`、`fn smooth_cave(area: Area, open: ref [bool]) -> [bool]`：细胞自动机洞穴生成与单步平滑（`true` 为空地，`rock` 约 `0.45` 时较自然）。
- `fn keep_largest(area: Area, open: ref [bool]) -> [bool]`：只保留最大一片连通空地，其余填死。
- `fn maze(seed: i32, area: Area) -> [bool]`：深度优先迷宫，`area` 的宽和高应为奇数。
- `fn scatter(seed: i32, width: fix, height: fix, gap: fix) -> [Vec2]`：在矩形区域内均匀撒点，任意两点间距不小于 `gap`。
- `fn island(seed: i32, area: Area) -> [fix]`：生成 `[-1, 1]` 范围的岛屿高度图，`0` 为海面。

```fx
module demo.worldgen_ex : any
use std.grid.*
use std.list.*
use std.worldgen.*

fn main() {
    let area = Area { w: 21, h: 11 }
    let rough = cave(7, area, 0.45)
    let open = keep_largest(area, &rough)
    let spots = scatter(7, 20.0, 10.0, 4.0)
    print("洞穴空地=" + format(open.count(fn(ok: bool) { ok })) + " 撒点=" + format(spots.len()))
}
```

运行 `fauxc run worldgen_ex.fx --call demo.worldgen_ex.main --frames 0` 输出 `洞穴空地=82 撒点=9`。

### `std.names`

按音节表组合风格一致的名字，或从一组现成样例学习相邻字符的二阶转移规律并生成类似新词。

- `struct NameStyle { starts: [Text], middles: [Text], ends: [Text], longest: i32 = 1 }`：定义开头、中间、结尾音节表与中间音节上限。
- `fn elven() -> NameStyle`、`fn dwarven() -> NameStyle`、`fn chinese_place() -> NameStyle`：三套内置音节表，模组可对其打补丁以改变整个世界的命名风格。
- `fn NameStyle.make(self: ref NameStyle, r: inout Rng) -> Text`、`fn NameStyle.many(self: ref NameStyle, r: inout Rng, count: i32) -> [Text]`：生成一个或一批互不重复的名字。
- `fn learn(examples: [Text]) -> Voice`、`fn Voice.make(self: ref Voice, r: inout Rng, longest: i32) -> Text`：从样例文本学习字符衔接规律并生成长度不超过 `longest` 的新词。

```fx
module demo.names_ex : any
use std.names.*
use std.random.*
use std.text.*

fn main() {
    var r = rng(5)
    let places = chinese_place().many(&r, 3)
    print(places.join("、"))
}
```

运行 `fauxc run names_ex.fx --call demo.names_ex.main --frames 0` 输出 `鹤洲、寒台、听台`。

### `std.motion`

提供缓动曲线、定长补间、隐式阻尼弹簧、帧率无关指数追随、冷却计时与固定节拍。时间单位由调用方决定（秒或帧数均可）。

- `enum Ease { Linear, Quad, Cubic, Sine, Expo, Back, Elastic, Bounce }`、`fn ease_in(kind: Ease, t: fix) -> fix`、`fn ease_out(kind: Ease, t: fix) -> fix`、`fn ease_in_out(kind: Ease, t: fix) -> fix`：把 `[0, 1]` 进度映射为缓动曲线。
- `fn tween(from: fix, to: fix, length: fix, kind: Ease) -> Tween`、`fn Tween.step(self: inout Tween, time: fix) -> fix`、`fn Tween.is_done(self: ref Tween) -> bool`：在固定时长内从 `from` 平滑过渡到 `to`。
- `fn spring(value: fix, tempo: fix, damping: fix) -> Spring`、`fn Spring.step(self: inout Spring, time: fix) -> fix`、`fn Spring.kick(self: inout Spring, speed: fix)`：隐式积分弹簧，步长较大也不会发散。
- `fn chase(x: fix, target: fix, half_life: fix, time: fix) -> fix`：按半衰期指数趋近目标，与步长拆分无关。
- `fn cooldown(length: i32) -> Cooldown`（配套 `tick`、`is_ready`、`use_up`）与 `fn beat(every: i32) -> Beat`（配套 `tick`）：冷却与周期节拍器。

```fx
module demo.motion_ex : any
use std.motion.*

fn main() {
    var tw = tween(0.0, 100.0, 1.0, Ease.Quad)
    let half = tw.step(0.5)
    var cd = cooldown(2)
    let a = cd.use_up()
    let b = cd.use_up()
    cd.tick()
    cd.tick()
    let c = cd.use_up()
    print("半程=" + format(half, 1) + " 冷却=" + (if a and not b and c { "正常" } else { "异常" }))
}
```

运行 `fauxc run motion_ex.fx --call demo.motion_ex.main --frames 0` 输出 `半程=75.0 冷却=正常`。

### `std.rig`

处理骨骼的朝向、位置与两节肢体弯折。约定角色面朝 `-z`、右手一侧是 `+x`、头顶是 `+y`，角度一律以“圈”为单位。

- `struct Place { x: Vec3, y: Vec3, z: Vec3, at: Vec3 }`、`fn place(at: Vec3) -> Place`、`fn turned(yaw: fix, pitch: fix = 0.0, roll: fix = 0.0) -> Place`：`Place` 是一个朝向加一个位置（`x`、`y`、`z` 为互相垂直的单位轴），用于把绑定姿势下的点搬到现在的位置；`place` 只平移不旋转，`turned` 在原点先向右歪 `roll`、再向前俯 `pitch`、最后向左转 `yaw`。
- `fn Place.turn(self: Place, v: Vec3) -> Vec3`、`fn Place.put(self: Place, p: Vec3) -> Vec3`：`turn` 只旋转方向，`put` 旋转并平移一个点。
- `fn Place.after(self: Place, other: Place) -> Place`、`fn Place.undo(self: Place) -> Place`、`fn Place.pinned(self: Place, joint: Vec3, at: Vec3) -> Place`：`a.after(b)` 是先做 `b` 再做 `a`（例如身体位置 `.after` 骨头位置得到骨头在世界里的位置）；`undo` 是反过来做，把搬过去的点搬回原处；`pinned` 朝向不变、调整位置，让绑定姿势下在 `joint` 的关节正好落在 `at`。
- `fn facing_along(along: Vec3, hint: Vec3) -> Place`、`fn swing(from: Place, to: Place) -> Place`、`fn shortest_arc(from: Vec3, to: Vec3) -> Place`、`fn Place.blend(self: Place, other: Place, t: fix) -> Place`：`facing_along` 以 `along` 为 y 轴、x 轴尽量朝 `hint` 构造朝向；`swing` 求从朝向 `from` 到 `to` 的转动；`shortest_arc` 求两个单位方向之间的最短转动；`blend` 在差得不远的两个朝向和位置之间插值。
- `struct Bent { middle: Vec3, tip: Vec3 }`、`fn reach(root: Vec3, target: Vec3, first: fix, second: fix, pole: Vec3) -> Bent`：从 `root` 伸向 `target` 计算两节肢体（长 `first`、`second`）的中间关节与末端位置，关节朝 `pole` 一侧弯；目标够不到就尽量伸直，不会拉长。
- `fn limb(rest_from: Vec3, rest_to: Vec3, rest_out: Vec3, from: Vec3, to: Vec3, out: Vec3) -> Place`：把绑定姿势下从 `rest_from` 到 `rest_to` 的一节搬到现在的两个端点 `from`、`to` 上，`rest_out` 与 `out` 分别指定前后姿势里这一节正面的朝向。
- `fn Array.matrices(self: ref [Place]) -> [f32]`：把每块骨头排成 12 个 `f32`（按行排列的 3×4 矩阵），即 `draw_skinned` 要的矩阵。

```fx
module demo.rig_ex : any
use std.rig.*
use std.vec.*

fn main() {
    let hip = vec3(0.0, 1.0, 0.0)
    let knee = vec3(0.0, 0.5, 0.0)
    let pole = vec3(0.0, 0.0, -1.0)
    let bent = reach(hip, vec3(0.0, 0.2, 0.0), 0.5, 0.5, pole)
    let thigh = limb(hip, knee, pole, hip, bent.middle, pole)
    let body = place(vec3(2.0, 0.0, 0.0)).after(turned(0.25))
    let world_thigh = body.after(thigh)
    let at = world_thigh.put(knee)
    let mats = [body, world_thigh].matrices()
    print("膝盖=(" + format(at.x, 2) + "," + format(at.y, 2) + "," + format(at.z, 2)
        + ") 矩阵数=" + format(mats.len()))
}
```

运行 `fauxc run rig_ex.fx --call demo.rig_ex.main --frames 0` 输出 `膝盖=(1.70,0.60,0.00) 矩阵数=24`。

### `std.cloth`

模拟挂在骨骼上的头发、斗篷、飘带、尾巴与链条。每一条由一串间距不变的珠子组成，头一颗钉在骨头上，其余的有惯性、会下坠、被风吹，也会往原形回弹，并可绕开身体与地面。

- `struct Strand { bone: i32, points: [Vec3], stiff: fix = 0.2, drag: fix = 3.4, collides: bool = true, ignore: [i32] = [] }`：描述一条珠串；`points` 是绑定姿势下各珠子的位置，头一颗钉在 `bone` 指定的骨头上，`stiff` 是每 1/60 秒向原形靠回的比例（`0` 为软绳，接近 `1` 较硬，越往末端越软），`drag` 是每秒损失的速度倍数，`collides` 与 `ignore` 控制是否绕开身体及不用绕开的骨头编号。
- `struct Capsule { bone: i32, a: Vec3, b: Vec3, ra: fix, rb: fix }`、`struct Seam { left: i32, right: i32 }`：`Capsule` 是绑在 `bone` 上、绑定姿势下从 `a` 到 `b`（两端半径分别为 `ra`、`rb`）的圆棒障碍；`Seam` 按挂上的编号把两条相邻珠串一颗对一颗缝成一片。
- `struct Cloth`、`fn cloth(solids: [Capsule] = []) -> Cloth`、`fn Cloth.hang(self: inout Cloth, strand: Strand) -> i32`：`cloth` 建一个空的 `Cloth`，`solids` 是挡住它的身体；`hang` 挂上一条 `Strand` 并返回它是第几条（从 `0` 起）。`Cloth` 的 `seams: [Seam] = []` 按这个编号把两条缝成一片，`floor: fix? = none` 是可选的地面高度；其余字段（珠子、上一步的位置等）是内部状态，由各方法维护，直接照着用即可。
- `fn Cloth.step(self: inout Cloth, bones: ref [Place], time: fix, weight: fix, wind: fn(Vec3) -> Vec3)`：向前推进 `time` 秒；`bones` 是每块骨头现在的位置，珠子就在那个坐标系里（通常是世界坐标），`weight` 是向下的重力加速度，`wind` 按位置给出风的加速度。调用时应先把 `bones` 放进一个变量再写成 `&bones`；`wind` 直接写在实参里，或者传一个有名字的函数，先存进 `let` 的函数值目前不能传。
- `fn Cloth.settle(self: inout Cloth, bones: ref [Place])`：立刻回到绑定形状并停住不动，用在瞬移之后，避免整条布从旧位置甩过来。
- `fn Cloth.places(self: ref Cloth, bones: ref [Place]) -> [Place]`：给每两颗相邻珠子之间算出一块骨头，按挂上去的次序排列，可直接接在角色骨骼后面转为矩阵；`bones` 与 `step` 时传入的相同。

```fx
module demo.cloth_ex : any
use std.cloth.*
use std.rig.*
use std.vec.*

fn main() {
    var ribbon = cloth()
    let id = ribbon.hang(Strand {
        bone: 0,
        points: [
            vec3(0.0, 0.0, 0.0), vec3(0.0, -0.2, 0.0),
            vec3(0.0, -0.4, 0.0), vec3(0.0, -0.6, 0.0),
        ],
        stiff: 0.05,
    })
    let bones = [place(vec3(0.0, 1.0, 0.0))]
    for _ in 0..30 {
        ribbon.step(&bones, 0.02, 9.8, fn(at: Vec3) { vec3(8.0, 0.0, 0.0) })
    }
    let joints = ribbon.places(&bones)
    let tip = joints[2].put(vec3(0.0, -0.6, 0.0))
    print("编号=" + format(id) + " 骨节=" + format(joints.len())
        + " 末端=(" + format(tip.x, 2) + "," + format(tip.y, 2) + ")")
}
```

运行 `fauxc run cloth_ex.fx --call demo.cloth_ex.main --frames 0` 输出 `编号=0 骨节=3 末端=(0.19,0.43)`。

### `std.color`

用 `0..1` 定点数表示颜色，支持 RGB 与 HSV 互转、十六进制读写、线性混合、相乘染色、感知亮度与多点渐变，在模拟域同样确定。

- `struct Rgb { r: fix, g: fix, b: fix }`、`fn rgb(r: fix, g: fix, b: fix) -> Rgb`、`fn hex(text: Text) -> Rgb?`、`fn Rgb.to_hex(self: Rgb) -> Text`、`fn Rgb.pack(self: Rgb) -> i32`：构造、十六进制互转与打包为 `0xRRGGBB`。
- `struct Hsv { h: fix, s: fix, v: fix }`、`fn hsv(h: fix, s: fix, v: fix) -> Rgb`、`fn Rgb.to_hsv(self: Rgb) -> Hsv`：色相（以圈为单位）与 RGB 互转。
- `fn Rgb.mix(self: Rgb, other: Rgb, t: fix) -> Rgb`、`fn Rgb.tint(self: Rgb, other: Rgb) -> Rgb`、`fn Rgb.brightness(self: Rgb) -> fix`：混合、相乘染色与人眼感知亮度。
- `fn Array.gradient(self: ref [Rgb], t: fix) -> Rgb`、`fn distinct(i: i32) -> Rgb`：沿色带平滑取色，或按黄金角生成彼此区分的调色板颜色。

```fx
module demo.color_ex : any
use std.color.*

fn main() {
    guard let sea = hex("#1e6496") else { return }
    guard let sand = hex("#e6cf99") else { return }
    let shore = sea.mix(sand, 0.5)
    print(shore.to_hex() + " 亮度=" + format(shore.brightness(), 2))
}
```

运行 `fauxc run color_ex.fx --call demo.color_ex.main --frames 0` 输出 `#829997 亮度=0.58`。

### `std.canvas`

面向终端与日志的字符画布、灰度字符、小型折线图、进度条与自动按显示宽度对齐的表格，中英文混排也能对齐。

- `struct Canvas { area: Area, cells: [i32] }`、`fn canvas(w: i32, h: i32) -> Canvas`：创建以空格填满的字符画布，越界笔画自动忽略。
- `fn Canvas.dot(self: inout Canvas, x: i32, y: i32, mark: Text)`、`write`、`line`、`fill`、`frame`、`circle`：点、文字、直线、填充矩形、边框与圆圈。
- `fn Canvas.lines(self: ref Canvas) -> [Text]`、`fn Canvas.show(self: ref Canvas)`：去行尾空格后导出文本行，或直接逐行 `print`。
- `fn shade(t: fix) -> Text`、`fn one_of(marks: Text, t: fix) -> Text`：把 `[0, 1]` 映射为由浅到深的字符。
- `fn sparkline(xs: ref [fix]) -> Text`、`fn bar(share: fix, width: i32) -> Text`、`fn table(rows: ref [[Text]]) -> [Text]`：单行折线图、进度条与带分隔线的表格。

```fx
module demo.canvas_ex : any
use std.canvas.*

fn main() {
    let curve: [fix] = [1.0, 3.0, 6.0, 4.0, 8.0]
    let rows = [["项目", "进度"], ["体力", bar(0.7, 10)], ["趋势", sparkline(&curve)]]
    for line in table(&rows) { print(line) }
}
```

运行 `fauxc run canvas_ex.fx --call demo.canvas_ex.main --frames 0` 输出：

```text
项目 │ 进度
─────┼───────────
体力 │ ███████░░░
趋势 │ ▁▃▆▄█
```

### `std.machine`

用 `(当前状态, 事件, 下一状态)` 三元组数组描述有限状态机，状态与事件使用调用方自己的枚举。规则按表内顺序匹配，未命中则保持原状态。

- `fn Array.after<S, E>(self: ref [(S, E, S)], state: S, event: E) -> S`：查询 `state` 收到 `event` 后的下一状态。
- `fn Array.reachable<S, E>(self: ref [(S, E, S)], state: S) -> [S]`：列出从 `state` 出发能到达的全部状态（含自身），便于检查孤立状态。

```fx
module demo.machine_ex : any
use std.machine.*

enum Door { Closed, Open, Locked }
enum Act { Push, Pull, Lock }

fn main() {
    let rules = [
        (Door.Closed, Act.Push, Door.Open),
        (Door.Open, Act.Pull, Door.Closed),
        (Door.Closed, Act.Lock, Door.Locked),
    ]
    let s1 = rules.after(Door.Closed, Act.Push)
    let seen = rules.reachable(Door.Closed)
    print("开门后=" + (if s1 == Door.Open { "开" } else { "关" }) + " 可达数=" + format(seen.len()))
}
```

运行 `fauxc run machine_ex.fx --call demo.machine_ex.main --frames 0` 输出 `开门后=开 可达数=3`。

### `std.toys`

收录几类规则简单而结果丰富的生成算法：康威生命游戏、一维初等元胞自动机、字符重写（L-system）与海龟作图。

- `fn life(area: Area, cells: ref [bool]) -> [bool]`、`fn lives_on(alive: bool, around: i32) -> bool`：环形边界生命游戏的单步演化与生死判定；给 `lives_on` 打补丁即可换用其他规则。
- `fn rule_step(rule: i32, cells: ref [bool]) -> [bool]`：一维元胞自动机单步推进，`rule` 取 `0..255`（如 30、90、110）。
- `fn grow(seed: Text, rules: [(Text, Text)], rounds: i32) -> Text`：按字符替换规则迭代生长文本。
- `fn turtle(program: Text, turn: fix) -> [(Vec2, Vec2)]`：按 `F`（前进并画线）、`f`（只走不画）、`+`/`-`（左右转 `turn` 圈）、`[`/`]`（入栈与回退位置朝向）生成线段列表。

```fx
module demo.toys_ex : any
use std.toys.*
use std.text.*

fn main() {
    let text = grow("A", [("A", "AB"), ("B", "A")], 5)
    let strokes = turtle("F+F-F", 0.25)
    print(text + " 长度=" + format(text.len()) + " 线段=" + format(strokes.len()))
}
```

运行 `fauxc run toys_ex.fx --call demo.toys_ex.main --frames 0` 输出 `ABAABABAABAAB 长度=13 线段=3`。

## 更多示例与模组

仓库的 `examples/` 目录下有洞穴找路、噪声岛屿、起名字、骰子分布、字符生长植物和体素瞭望六个完整程序，以及 `examples/mods/` 下的三个模组，均可直接运行：

```sh
fauxc run examples/cave.fx --call cave.main --frames 0
fauxc run examples/cave.fx --mod examples/mods/wide_caves.fx --call cave.main --frames 0
```

第二条命令挂载的模组只改了 `std.worldgen.smooth_cave` 里的一个数字，示范程序本身没有修改，画出的洞穴却明显更宽敞。更详细的上手演示见 [用标准库写小程序](../tour/using-std.md)。

接下来读什么：[编译器 `fauxc`](compiler.md)。
