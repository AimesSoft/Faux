# 标准库

标准库放在 `std/` 里，每个文件是一个模块。`std.core` 自动引入到所有模块，其余的写一行 `use` 就能用，例如 `use std.random.*`。命令行工具会自己找到用到的那几个模块，不必把文件列出来；没有 `use` 的模块不会装载，也不占地方。

除了 `std.core`、`std.shell` 和几个底层函数，标准库都是用 Faux 写的普通代码，因此模组可以像修改别的代码那样修改它。`examples/mods/` 里有三个这样的模组。

绘制和输入接口不在标准库里，而是由各自外壳声明并提供（例如 `shell/wgpu/api/` 下的 `wgpu.gfx` 与 `wgpu.input` 属于 `wgpu` 外壳）。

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

## 用 Faux 写的模块

下面每个模块都能在所有计算域里使用。涉及小数的函数都用定点数，结果在所有平台上逐位相同。函数的说明写在源文件里，和代码放在一起。

| 模块 | 内容 |
| :--- | :--- |
| `std.math` | 向下取整的除法、平方根、整数次幂、指数与对数、插值、角度 |
| `std.bits` | 整数的逐位运算，定点数与底层整数的互换 |
| `std.list` | 数组的查找、映射、筛选、折叠、切片、稳定排序和二分查找 |
| `std.text` | 按字符计数的切片、查找、分割与连接，大小写、对齐、读数字 |
| `std.stats` | 平均、方差、分位数、直方图，以及边收边算的统计 |
| `std.hash` | 整数、坐标和文本的散列 |
| `std.random` | 由种子决定的随机数、骰子（`3d6+2`）、按份量挑选、洗牌、抽签袋 |
| `std.noise` | 二维和三维的值噪声、梯度噪声、分形叠加、山脊、细胞噪声 |
| `std.vec` | 二维和三维的向量，定点数的和整数的 |
| `std.grid` | 平面格子的下标与坐标换算、邻格、直线 |
| `std.path` | 灌水、连通区域、找路、视野 |
| `std.voxel` | 方块世界的区块换算、坐标打包、盒子、视线穿过的方块、碰撞 |
| `std.collections` | 优先队列、环形缓冲（也当双端队列用）、并查集 |
| `std.worldgen` | 洞穴、迷宫、岛屿、匀称地撒点 |
| `std.names` | 按音节拼名字，或者从一批名字里学着起新的 |
| `std.motion` | 缓动、补间、弹簧、追随、冷却、节拍 |
| `std.color` | RGB 与 HSV、十六进制写法、混合、渐变 |
| `std.canvas` | 用文字画图、表格、小型折线图和进度条 |
| `std.machine` | 用一张表描述的状态机 |
| `std.toys` | 生命游戏、一维元胞自动机、按规则生长的文本和海龟作图 |

随机数生成器是一个普通的值。把它放进 `resource`，它就跟着存档和回滚；同一个种子总是得到同一串数：

```fx
module tavern : any
use std.random.*

fn main() {
    var r = rng(7)
    if let kind = dice("3d6+2") { print("掷出 " + format(r.roll(kind))) }
    print(["麦酒", "苹果汁", "谜之汤"].pick(&r) ?? "打烊了")
}
```

`examples/` 里还有洞穴找路、噪声岛屿、起名字、骰子分布、按规则长出来的植物和体素瞭望，每个都能直接运行，例如：

```sh
fauxc run examples/cave.fx --call cave.main --frames 0
fauxc run examples/cave.fx --mod examples/mods/wide_caves.fx --call cave.main --frames 0
```

第二条命令装上了一个模组。它只改了标准库里造洞穴的一个数字，示范程序本身没有变，画出来的洞穴却宽敞了许多。

接下来读什么：[编译器 `fauxc`](compiler.md)。
