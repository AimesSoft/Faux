# 标准库

标准库源码在 `std/` 目录中，每个文件定义一个模块。所有模块都自动引入 `std.core`。其余模块按需导入，例如 `use std.random.*`。`fauxc` 自动加载导入的模块及其依赖。显式传入同名模块时，以传入的文件为准。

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
extern fn text_len(text: Text) -> i32
extern fn text_take(text: Text, count: i32) -> Text
extern fn text_drop(text: Text, count: i32) -> Text
extern fn text_contains(text: Text, part: Text) -> bool
extern fn print(line: Text)
```

`format` 将数值转为文本，`digits` 指定小数位数。`text_len`、`text_take` 和 `text_drop` 按 Unicode 码点计数，分别返回长度、前缀和去掉前缀后的文本。`text_contains` 检查子串，区分大小写。

`print` 的输出随当前操作提交。操作因故障回滚时，未提交的输出会被丢弃。`fauxc run` 逐行打印已提交的文本，`--dump` 将这些行保存在 `output` 数组中。

```fx
module print_ex : any

fn main() {
    print("n = " + format(42))
}
```

运行 `fauxc run print_ex.fox --call print_ex.main --frames 0` 可看到输出行 `n = 42`。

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

宿主用 `ChannelEvent` 传递输入。每个事件包含对端 `peer`、频道 `channel`、接收序号 `sequence`、状态 `status` 和字节数组 `data`。序号在接收端从 1 递增。状态 0 表示收到消息，1 表示消息过长，2 表示未授权，3 表示对端队列已满，4 表示断开。

## `std.shell`

`std.shell` 声明宿主向 `sim` 域提供的状态快照和持久化接口。

### 类型

```fx
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
```

- `SaveSlot` 标识保存槽。
- `SaveTicket` 是宿主签发的不可复制票据（`unique struct`），每张绑定一个保存槽。只能在 `with` 块内持有，通过 `own` 和 `move` 传递。
- `WorldSnapshot` 表示会话状态快照。

### 保存快照

```fx
extern fn SaveSlot.custom(path: Text) -> SaveSlot
extern fn snapshot() -> WorldSnapshot
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
```

- `SaveSlot.custom` 用自定义路径构造保存槽。
- `snapshot` 返回 `WorldSnapshot`，跳过 [`transient var`](../tour/module-state.md)。
- `save_ticket` 在 `with` 语句中向宿主申请票据。
- `write_save` 请求保存快照。宿主在提交后处理请求。指定的槽位必须与票据绑定的槽位一致。

## `std.edit`

`std.edit` 在 `sim` 域提供函数修订和整数结果补丁。它使用 `std.program` 绑定的当前程序版本。参见[计数器示例](../live/self-edit.md)。

`definition(name)` 记录限定名和当前版本。`Definition.revise(body)` 检查新的函数体。`Definition.entry()` 选择函数入口，`Definition.call_to(target)` 选择唯一的直接调用。

`Site.adjust(id, edit)` 接受补丁的限定名和一个 `IntegerEdit` 值。可用的操作是 `Add`、`Scale`、`Replace`、`AtLeast` 和 `AtMost`，参数均为 `i32`。

`Change.submit()` 返回 `Request`。用 `Request.status()` 查询结果，用 `Request.forget()` 释放结果。释放结果不会取消申请。

```fx
enum Status { Unknown, Pending, Adopted, Stale, Blocked(Text), Conflict(Text), Failed(Text) }
```

## `std.program`

`std.program` 声明在 `sim` 域，随完整发布物的参考实例与原生交付实例自动绑定，供程序在运行中查询当前版本与定义、构造变更并申请采用。完整用法和可复现示例见[程序自我修改与再次发布](../live/self-edit.md)。

```fx
extern fn current_program() -> Text
extern fn direct_calls(owner: Text, target: Text) -> [Text]
extern fn inspect_definition(id: Text) -> Text
extern fn observe_field(id: Text, limit: i32) -> Text
extern fn inspect_frames(region: Text) -> Text
extern fn build_change(edits: Text) -> Text
extern fn revise_definition(id: Text, body: Text) -> Text
extern fn patch_integer(id: Text, target: Text, site: Text, operation: Text, value: i32) -> Text
extern fn analyze_change(change: Text) -> Text
extern fn request_adoption(change: Text) -> i64
extern fn request_migration(change: Text, migration: Text) -> i64
extern fn adoption_result(request: i64) -> Text
extern fn forget_result(request: i64)
extern fn read_property(document: Text, pointer: Text) -> Text
extern fn compose_changes(changes: [Text]) -> Text
extern fn preview_edits(edits: Text, name: Text) -> Text
extern fn quote_text(content: Text) -> Text
extern fn replace_property(document: Text, pointer: Text, value: Text) -> Text
```

`std/` 还提供运行时绑定的 `std.tasks`（结构化子任务 `start_child`、`poll_child`、`cancel_child`、`on_cancel`、`forget_child`）和 `std.io`（文件、TCP 与时钟异步操作 `read_file`、`write_file`、`tcp_exchange`、`unix_millis`、`poll_io`、`cancel_io`、`pending_io`），同样声明在 `sim` 域，由支持对应服务的宿主提供。

## 用 Faux 写的模块

以下模块声明在 `any` 域，可以在各个计算域使用。本页列出常用类型和函数。完整定义见 [`std/` 源码](https://github.com/AimesSoft/Faux/tree/main/std)。

| 模块 | 用途 |
| :--- | :--- |
| [`std.bits`](#stdbits) | 整数的逐位运算，以及定点数与底层 64 位整数的互换 |
| [`std.math`](#stdmath) | 整数取整除法、平方根、次幂、指数与对数、插值与角度 |
| [`std.list`](#stdlist) | 数组的构造、查找、映射、筛选、折叠、切片、稳定排序与二分查找 |
| [`std.text`](#stdtext) | 按 Unicode 码点计数的文本切片、查找、分割、连接、对齐与解析数字 |
| [`std.hash`](#stdhash) | 整数、坐标与文本的确定性 32 位散列 |
| [`std.stats`](#stdstats) | 数组与流式数据的均值、方差、标准差、分位数与直方图 |
| [`std.vec`](#stdvec) | 二维与三维的定点数向量（`Vec2`、`Vec3`）和整数格点（`Int2`、`Int3`） |
| [`std.random`](#stdrandom) | 伪随机数、加权选择、随机排列和不重复抽样 |
| [`std.noise`](#stdnoise) | 二维与三维的值噪声、梯度噪声、分形叠加、山脊与细胞噪声 |
| [`std.grid`](#stdgrid) | 平面格子的坐标与下标换算、邻格与栅格直线 |
| [`std.collections`](#stdcollections) | 优先队列（小根堆）、环形队列与并查集 |
| [`std.path`](#stdpath) | 广度优先灌水、连通区域编号、带权寻路与对称视野 |
| [`std.voxel`](#stdvoxel) | 三维网格坐标、包围盒、射线步进与碰撞检测 |
| [`std.names`](#stdnames) | 按音节规则拼名字，或从样例列表学习并生成新名字 |
| [`std.motion`](#stdmotion) | 缓动曲线、补间、隐式弹簧、指数追随、冷却与节拍 |
| [`std.rig`](#stdrig) | 骨骼朝向与位置、两节肢体弯折、骨骼对齐与蒙皮矩阵 |
| [`std.cloth`](#stdcloth) | 布料模拟、碰撞约束与缝合 |
| [`std.color`](#stdcolor) | 定点数 RGB 与 HSV 互转、十六进制读写、混合、染色与渐变 |
| [`std.canvas`](#stdcanvas) | 字符画布、绘图原语、进度条、小型折线图与对齐表格 |
| [`std.machine`](#stdmachine) | 用规则表描述的有限状态机与可达状态分析 |
| [`std.toys`](#stdtoys) | 元胞自动机、字符重写系统与海龟作图 |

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

运行 `fauxc run bits_ex.fox --call demo.bits_ex.main --frames 0` 输出 `5, 0.75`。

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

运行 `fauxc run math_ex.fox --call demo.math_ex.main --frames 0` 输出 `-4, 12.50, 1.414, 0.25`。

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

运行 `fauxc run list_ex.fox --call demo.list_ex.main --frames 0` 输出 `3, 15, 3`。

### `std.text`

按字符（Unicode 码点）操作文本，例如 `"样本".len()` 为 `2`。底层的 `Text.codes` 与 `text_from_codes` 由运行时提供，其余方法使用码点数组。需要反复按下标读取字符时，可先调用 `codes()`，再访问返回的数组。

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
    let raw = "  样本, 42, 3.5  "
    let parts = raw.trim().split(",")
    let n = parts[1].trim().to_int() ?? 0
    let x = parts[2].trim().to_fix() ?? 0.0
    print(parts[0] + " 字数=" + format(parts[0].len()) + " 宽度=" + format(parts[0].width())
        + " 合计=" + format(fix(n) + x, 1))
}
```

运行 `fauxc run text_ex.fox --call demo.text_ex.main --frames 0` 输出 `样本 字数=2 宽度=4 合计=45.5`。

### `std.hash`

把整数、坐标或文本确定性地打散为 `0..4294967296` 范围内的 32 位散列值（存放在 `i64` 中）。相同种子与输入得到相同结果，不依赖访问次序。

- `fn seeded(seed: i32) -> i64`、`fn mix(state: i64, value: i64) -> i64`、`fn finish(state: i64) -> i64`：流式散列三步接口，可依次加入多个数。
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

运行 `fauxc run hash_ex.fox --call demo.hash_ex.main --frames 0` 输出 `1297669941, 0.8495`。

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

运行 `fauxc run stats_ex.fox --call demo.stats_ex.main --frames 0` 输出 `平均=16.0 中位=14.0 标准差=5.22`。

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

运行 `fauxc run vec_ex.fox --call demo.vec_ex.main --frames 0` 输出 `5.0, (0.0,1.0), 5`。

### `std.random`

`rng(seed)` 从种子创建伪随机数流。用 `fork` 按标签派生子流，不改变原来的取值顺序。

- `struct Rng { seed: i32, drawn: i64 = 0 }`、`fn rng(seed: i32) -> Rng`、`fn Rng.fork(self: ref Rng, label: Text) -> Rng`：创建或按标签分叉随机数流。
- `fn Rng.below(self: inout Rng, n: i32) -> i32`、`fn Rng.between(self: inout Rng, low: i32, high: i32) -> i32`：生成 `[0, n)` 或 `[low, high]` 内的随机整数。
- `fn Rng.unit(self: inout Rng) -> fix`、`fn Rng.within(self: inout Rng, low: fix, high: fix) -> fix`、`fn Rng.chance(self: inout Rng, share: fix) -> bool`、`fn Rng.normal(self: inout Rng, middle: fix, spread: fix) -> fix`：均匀小数、概率判定与正态分布。
- `fn Array.pick<T>(self: ref [T], r: inout Rng) -> T?`、`fn Array.weighted(self: ref [i32], r: inout Rng) -> i32?`、`fn Array.shuffle<T>(self: inout [T], r: inout Rng)`、`fn Array.sample<T>(self: ref [T], r: inout Rng, count: i32) -> [T]`：等权挑一项、按权重挑下标、就地洗牌与不重复抽样。
- `struct Bag { counts: [i32], rest: [i32] }`、`fn bag(counts: [i32]) -> Bag`、`fn Bag.draw(self: inout Bag, r: inout Rng) -> i32?`：按配额装袋，抽空自动补满。

```fx
module demo.random_ex : any
use std.random.*

fn main() {
    var r = rng(7)
    let sample = [1, 2, 3, 4].sample(&r, 2)
    print(format(sample.len()))
}
```

运行 `fauxc run random_ex.fox --call demo.random_ex.main --frames 0` 输出 `2`。

### `std.noise`

按种子与坐标计算二维或三维噪声。缩放输入坐标可以调整采样频率。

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

运行 `fauxc run noise_ex.fox --call demo.noise_ex.main --frames 0` 输出 `-0.168, 0.626, 边距=0.468`。

### `std.grid`

`Area` 保存二维网格的宽和高，负责平面坐标与一维数组下标的换算，以及界内邻格遍历。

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

运行 `fauxc run grid_ex.fox --call demo.grid_ex.main --frames 0` 输出 `邻格=2 直线格数=5`。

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

运行 `fauxc run collections_ex.fox --call demo.collections_ex.main --frames 0` 输出 `先中晚 同组=是 组数=2`。

### `std.path`

在 `std.grid.Area` 平面格子上做灌水距离场、连通区域划分、带权最短路径与对称阴影投射视野。

- `fn flood(area: Area, open: ref [bool], from: i32) -> [i32]`：从 `from` 出发四方向走到每一格的最少步数，不可达为 `-1`。
- `fn downhill(area: Area, steps: ref [i32], from: i32) -> i32` 沿 `flood` 距离场向起点走一步，多个起点可以共用同一个距离场。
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

运行 `fauxc run path_ex.fox --call demo.path_ex.main --frames 0` 输出 `步数=8 可见格=9`。

### `std.voxel`

三维网格的几何与碰撞工具，包括 16×16×16 区块换算、21 位三坐标打包、半开整数盒、体素视线步进（DDA）以及轴分离滑动碰撞。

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
    let shape = body(vec3(0.5, 1.0, 0.5), 0.6, 1.8)
    let floor_blk = block_body(int3(0, 0, 0))
    let fall = shape.clip_y(floor_blk, -2.0)
    print("区块=(" + format(c.x) + "," + format(c.y) + "," + format(c.z) + ") 命中x="
        + format(r.block.x) + " 落距=" + format(fall, 1))
}
```

运行 `fauxc run voxel_ex.fox --call demo.voxel_ex.main --frames 0` 输出 `区块=(-1,0,1) 命中x=3 落距=0.0`。

### `std.names`

按音节表组合风格一致的名字，或从一组现成样例学习相邻字符的二阶转移规律并生成类似新词。

- `struct NameStyle { starts: [Text], middles: [Text], ends: [Text], longest: i32 = 1 }`：定义开头、中间、结尾音节表与中间音节上限。
- `fn chinese_place() -> NameStyle` 返回内置的中文地名音节表。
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

运行 `fauxc run names_ex.fox --call demo.names_ex.main --frames 0` 输出 `鹤洲、寒台、听台`。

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

运行 `fauxc run motion_ex.fox --call demo.motion_ex.main --frames 0` 输出 `半程=75.0 冷却=正常`。

### `std.rig`

提供骨骼变换、两节连杆的逆运动学计算和蒙皮矩阵。坐标系以前方为 `-z`，右方为 `+x`，上方为 `+y`。角度单位为圈。

- `struct Place { x: Vec3, y: Vec3, z: Vec3, at: Vec3 }`、`fn place(at: Vec3) -> Place`、`fn turned(yaw: fix, pitch: fix = 0.0, roll: fix = 0.0) -> Place` 定义刚体变换，`x`、`y`、`z` 为互相垂直的单位轴，`at` 为平移量。`place` 只平移，`turned` 在原点依次应用 `roll`、`pitch` 和 `yaw`。
- `fn Place.turn(self: Place, v: Vec3) -> Vec3`、`fn Place.put(self: Place, p: Vec3) -> Vec3`：`turn` 只旋转方向，`put` 旋转并平移一个点。
- `fn Place.after(self: Place, other: Place) -> Place`、`fn Place.undo(self: Place) -> Place`、`fn Place.pinned(self: Place, joint: Vec3, at: Vec3) -> Place` 用于组合和调整变换。`a.after(b)` 先应用 `b` 再应用 `a`。`undo` 计算逆变换。`pinned` 保持朝向不变，调整平移量，使 `joint` 落在 `at`。
- `fn facing_along(along: Vec3, hint: Vec3) -> Place`、`fn swing(from: Place, to: Place) -> Place`、`fn shortest_arc(from: Vec3, to: Vec3) -> Place`、`fn Place.blend(self: Place, other: Place, t: fix) -> Place`：`facing_along` 以 `along` 为 y 轴、x 轴尽量朝 `hint` 构造朝向；`swing` 求从朝向 `from` 到 `to` 的转动；`shortest_arc` 求两个单位方向之间的最短转动；`blend` 在差得不远的两个朝向和位置之间插值。
- `struct Bent { middle: Vec3, tip: Vec3 }`、`fn reach(root: Vec3, target: Vec3, first: fix, second: fix, pole: Vec3) -> Bent`：从 `root` 伸向 `target` 计算两节肢体（长 `first`、`second`）的中间关节与末端位置，关节朝 `pole` 一侧弯；目标够不到就尽量伸直，不会拉长。
- `fn limb(rest_from: Vec3, rest_to: Vec3, rest_out: Vec3, from: Vec3, to: Vec3, out: Vec3) -> Place`：把绑定姿势下从 `rest_from` 到 `rest_to` 的一节搬到现在的两个端点 `from`、`to` 上，`rest_out` 与 `out` 分别指定前后姿势里这一节正面的朝向。
- `fn Array.matrices(self: ref [Place]) -> [f32]` 将每个变换导出为按行排列的 3×4 矩阵，占 12 个 `f32`。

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

运行 `fauxc run rig_ex.fox --call demo.rig_ex.main --frames 0` 输出 `膝盖=(1.70,0.60,0.00) 矩阵数=24`。

### `std.cloth`

用固定长度的线段连接质点。每条链的第一个点附着在指定骨骼上，其余点受重力、风和碰撞约束影响。

- `Strand` 指定锚点骨骼 `bone`、初始位置数组 `points`、刚度 `stiff` 和阻尼 `drag`。`collides` 与 `ignore` 控制碰撞检测。
- `Capsule` 定义两端半径可不同的碰撞体。`Seam` 按索引连接两条链的对应质点。
- `cloth(solids)` 从一组碰撞体创建模拟。`Cloth.hang(strand)` 加入一条链并返回编号。`seams` 指定缝合关系，`floor` 指定可选的地面高度。
- `Cloth.step(&bones, time, weight, wind)` 将模拟推进 `time` 秒。`bones` 是骨骼变换数组，`weight` 是重力加速度，`wind` 是类型为 `fn(Vec3) -> Vec3` 的位置到加速度的函数。
- `Cloth.settle(&bones)` 恢复绑定姿势并清零速度。
- `Cloth.places(&bones)` 按加入顺序返回每段对应的变换，可用 `matrices()` 导出矩阵。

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

运行 `fauxc run cloth_ex.fox --call demo.cloth_ex.main --frames 0` 输出 `编号=0 骨节=3 末端=(0.19,0.43)`。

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

运行 `fauxc run color_ex.fox --call demo.color_ex.main --frames 0` 输出 `#829997 亮度=0.58`。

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
    let rows = [["项目", "进度"], ["导入", bar(0.7, 10)], ["趋势", sparkline(&curve)]]
    for line in table(&rows) { print(line) }
}
```

运行 `fauxc run canvas_ex.fox --call demo.canvas_ex.main --frames 0` 输出：

```text
项目 │ 进度
─────┼───────────
导入 │ ███████░░░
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

运行 `fauxc run machine_ex.fox --call demo.machine_ex.main --frames 0` 输出 `开门后=开 可达数=3`。

### `std.toys`

提供元胞自动机、字符重写（L-system）与海龟作图。

- `fn life(area: Area, cells: ref [bool]) -> [bool]`、`fn lives_on(alive: bool, around: i32) -> bool` 用于环形边界二维元胞自动机的单步演化与状态判定。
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

运行 `fauxc run toys_ex.fox --call demo.toys_ex.main --frames 0` 输出 `ABAABABAABAAB 长度=13 线段=3`。

参见[用标准库写小程序](../tour/using-std.md)、[编译器 `fauxc`](compiler.md)和[运行与发布工具 `faux-live`](faux-live.md)。
