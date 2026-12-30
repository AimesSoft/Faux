# 集合

本页介绍 Faux 的内建集合类型：动态数组、定长数组、`Map`、`OrderedMap` 与 `Set`，以及它们在值语义和确定性方面的约定。

## 数组：`[T]` 与 `[T; N]`

动态数组写作 `[T]`，字面量用方括号表示：

```fx
module demo.collections : sim

fn collect_even(limit: i32) -> [i32] {
    var result: [i32] = []
    for i in 0..limit {
        if i % 2 == 0 { result.push(i) }
    }
    move result
}
```

长度固定的数组写作 `[T; N]`，适合矩阵、固定大小的缓冲区这类定长连续数据。定长数组可以直接用数组字面量构造（包括嵌套的二维数组字面量）；字面量里给出的元素个数必须与类型里的长度一致，不一致会报编译错误：

```fx
struct Buffer {
    cells: [i32; 16]
    rows: [[i32; 2]; 2] = [[1, 2], [3, 4]]
}
var buffer: Buffer = default

fn clear_buffer() {
    for i in 0..16 {
        buffer.cells[i] = 0
    }
}

fn pair_sum() -> fix {
    let b: [fix; 2] = [0.5, 1.5]
    b[0] + b[1]
}
```

数组使用方括号下标访问，例如 `buffer.cells[i]`。无论是读取还是赋值，下标越界都会直接触发运行时故障；数组下标赋值不会自动扩容或插入元素。

动态数组在 `std.core` 中提供以下基础操作（引入 `std.list.*` 还可获得 `map`、`filter`、`fold`、`sort`、`slice`、`find`、`unique`、`lower_bound` 等常用方法，优先队列、环形缓冲与并查集见 `std.collections`，完整说明见 [标准库](../reference/std.md)）：

- `len()`：返回元素个数（`i32`）。
- `first()`：返回第一个元素，空数组返回 `none`。
- `push(item)`：在末尾追加元素。
- `pop()`：取走并返回末尾元素，空数组返回 `none`。
- `clear()`：清空数组。
- `contains(item)`：检查数组是否包含该元素。

```fx
module demo.array_ops : sim

fn demo() -> i32 {
    var xs: [i32] = [10, 20, 30]
    let has20 = xs.contains(20)
    let tail = xs.pop() ?? 0
    let count = xs.len()
    xs.clear()
    if has20 { tail + count + xs.len() } else { -1 }
}
```

运行 `fauxc run array_ops.fox --call demo.array_ops.demo --frames 0` 返回 `32`（`30 + 2 + 0`）。

## `Map<K, V>` 与 `OrderedMap<K, V>`

为了避免不同实现下哈希桶顺序造成遍历结果分叉，映射分成两种类型：

- `Map<K, V>`：只能按键查找、写入、查询和删除，不能直接用 `for` 遍历（编译器拒绝）；需要遍历时改用 `OrderedMap<K, V>`。
- `OrderedMap<K, V>`：承诺确定的键序，可直接用 `for (k, v) in ...` 遍历。

构造空映射分别写作 `Map()` 和 `OrderedMap()`。两者的下标读写遵循三条规则：

- 赋值 `m[k] = v`：键不存在时自动插入新项，键已存在时覆盖旧值。
- 读取 `m[k]`：键缺失时直接触发运行时故障；可能缺失的读取应写 `m[k]?`，返回 `V?`。
- 取位置 `alias` 或 `&m[k]`：要求该键已经存在；可能缺失时应写 `if alias v = m[k]?` 或 `guard alias v = m[k]? else { ... }`。

`Map` 与 `OrderedMap` 都提供四个方法：

- `insert(key, value)`：键不存在时插入新项并返回 `true`，已存在时不改动原值、返回 `false`。
- `has(key)`：查键是否存在，返回 `bool`。
- `remove(key)`：删除该键并返回原值，未找到时返回 `none`。
- `len()`：返回键值对数量（`i32`）。

带 `?` 的下标与 `has` 只放过“键不存在”这一种情形；如果容器本身所在的位置已经失效，它们仍会触发位置失效故障，详见 [位置与别名](places.md)。

```fx
module demo.maps_ex : sim

fn demo() -> i32 {
    var stock: Map<Text, i32> = Map()
    let added = stock.insert("apple", 3)
    let dup = stock.insert("apple", 99)
    stock["bread"] = 5
    let had = stock.has("apple")
    let took = stock.remove("apple") ?? 0

    var totals: OrderedMap<Text, i32> = OrderedMap()
    totals["beta"] = 20
    totals["alpha"] = 10
    var sum = 0
    for (name, amount) in totals {
        print(name + "=" + format(amount))
        sum += amount
    }
    let removed = totals.remove("beta") ?? 0
    if added and not dup and had { took + stock.len() + sum + removed + totals.len() } else { -1 }
}
```

运行 `fauxc run maps_ex.fox --call demo.maps_ex.demo --frames 0` 会按确定键序先打印 `alpha=10`，再打印 `beta=20`，返回 `55`（`3 + 1 + 30 + 20 + 1`）。

## 集合：`Set<T>`

`Set<T>` 保存不重复的元素，构造空集合写作 `Set()`。它提供四个方法：

- `insert(item)`：插入元素；插入新项时返回 `true`，该项已存在时返回 `false`。
- `remove(item)`：删除元素；删掉已有项时返回 `true`，该项不存在时返回 `false`。
- `has(item)`：查询是否包含该元素，返回 `bool`。
- `len()`：返回元素数量（`i32`）。

`Set<T>` 可以直接用 `for` 按元素顺序遍历，循环变量是只读的值：

```fx
module demo.set_ex : sim

fn demo() -> i32 {
    var tags: Set<Text> = Set()
    let a = tags.insert("json")
    let b = tags.insert("csv")
    let dup = tags.insert("csv")
    for tag in tags {
        print(tag)
    }
    let removed = tags.remove("csv")
    if a and b and not dup and removed and tags.has("json") {
        tags.len()
    } else {
        -1
    }
}
```

运行 `fauxc run set_ex.fox --call demo.set_ex.demo --frames 0` 按元素顺序先打印 `csv`、再打印 `json`，返回 `1`。

## 什么可以作键

`Map`、`OrderedMap` 的键和 `Set` 的元素不限于文本或整数。可以使用文本（`Text`）、`bool`、各种整数、定点数（`fix`）、浮点数（`f32`、`f64`）、枚举、结构、元组、可选值、数组和注册表编号（`Id<R>`），也可以互相嵌套组合，例如用 `Set<(i32, i32)>` 记录矩阵下标。

函数值和包含函数值的类型不能作键。

`OrderedMap` 和 `Set` 的遍历次序完全由键值决定，与插入先后无关：

- 各类数值按大小排序。
- `bool` 中 `false` 在 `true` 前。
- 文本按 UTF-8 字节逐字节比较。
- 结构和元组从第一个成员起逐个比较。
- 枚举先按分支声明的先后排，同一分支再比较载荷。
- 可选值中 `none` 在有值之前，都有值时再比较里面的值。
- 数组逐项比较，前面各项都相同时较短的在前。
- 注册表编号按条目的登记顺序排序。

下面用 `(i32, i32)` 元组作坐标，分别放进 `OrderedMap` 和 `Set`：

```fx
module demo.grid_keys : sim

fn demo() -> i32 {
    var labels: OrderedMap<(i32, i32), Text> = OrderedMap()
    labels[(1, 0)] = "A"
    labels[(0, 2)] = "C"
    labels[(0, -1)] = "B"

    var marked: Set<(i32, i32)> = Set()
    marked.insert((1, 0))
    marked.insert((0, -1))

    for ((x, y), kind) in labels {
        let mark = if marked.has((x, y)) { "*" } else { "" }
        print(format(x) + "," + format(y) + ":" + kind + mark)
    }
    marked.len()
}
```

运行 `fauxc run grid_keys.fox --call demo.grid_keys.demo --frames 0` 会按坐标次序依次打印 `0,-1:B*`、`0,2:C`、`1,0:A*`，返回 `2`。

## 值语义与传递方式

集合遵循值语义，同时避免大的集合被悄悄复制：动态数组 `[T]`、`Map`、`OrderedMap`、`Set` 从已有位置读出时只做共享，可以读、遍历、比较、传给按值参数或绑定给 `let`；要把已有集合保存到可独立修改或返回的地方（绑定给 `var`、写进字段或容器、作为函数返回值），需要显式写 `.clone()` 复制一份，或者用 `move` 把来源移交出去（如上面 `collect_even` 末尾的 `move result`）。定长数组 `[T; N]` 照常按值复制。

只想读取或就地修改原容器时，应通过 `ref` / `inout` 传递位置，或用 `alias` 绑定位置。

关于对数组和 Map 执行插删、覆盖、重排与整体替换时已有位置如何变化，见 [位置与别名](places.md)。

下一节为[模块与域](modules.md)。
