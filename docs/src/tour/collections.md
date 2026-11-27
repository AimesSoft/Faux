# 集合

本页介绍 Faux 的内建集合类型：动态数组、定长数组、`Map` 与 `OrderedMap`，以及它们在值语义和确定性方面的约定。

## 数组：`[T]` 与 `[T; N]`

动态数组写作 `[T]`，字面量用方括号表示：

```fx
module demo.collections : sim

fn collect_even(limit: i32) -> [i32] {
    var result: [i32] = []
    for i in 0..limit {
        if i % 2 == 0 { result.push(i) }
    }
    result
}
```

长度固定的数组写作 `[T; N]`，适合棋盘、背包格子这类定长连续数据：

```fx
resource board { cells: [i32; 16] }

fn clear_board() {
    for i in 0..16 {
        world.board.cells[i] = 0
    }
}
```

数组使用方括号下标访问，例如 `world.board.cells[i]`。无论是读取还是赋值，下标越界都会直接触发运行时故障；数组下标赋值不会自动扩容或插入元素。基础操作 `len`、`first`（返回 `T?`）与 `push` 见 [标准库](../reference/std.md)。

## `Map<K, V>` 与 `OrderedMap<K, V>`

为了避免不同实现下哈希桶顺序造成遍历结果分叉，映射分成两种类型：

- `Map<K, V>`：只能按键查找、写入与删除，不能直接用 `for` 遍历（编译器拒绝）；需要遍历时改用 `OrderedMap<K, V>`。
- `OrderedMap<K, V>`：承诺确定的遍历顺序，可直接用 `for` 遍历。

下面用 `Map<Text, i32>` 表示背包里的物品数量：

```fx
component Bag { items: Map<Text, i32> }

fn add_item(items: inout Map<Text, i32>, name: Text, count: i32) {
    items[name] = (items[name]? ?? 0) + count
}

fn take_item(items: inout Map<Text, i32>, name: Text, count: i32) -> bool {
    guard let have = items[name]?, have >= count else { return false }
    items[name] = have - count
    true
}
```

构造空 Map 写作 `Map()`。`Map` 的下标读写遵循三条规则：

- 赋值 `m[k] = v`：键不存在时自动插入新项，键已存在时覆盖旧值。
- 读取 `m[k]`：键缺失时直接触发运行时故障；可能缺失的读取应写 `m[k]?`，返回 `V?`。
- 取位置 `alias` 或 `&m[k]`：要求该键已经存在；可能缺失时应写 `if alias v = m[k]?` 或 `guard alias v = m[k]? else { ... }`。

需要按确定顺序遍历全部键值对时，使用 `OrderedMap<K, V>`：

```fx
fn sum_scores() -> i32 {
    var scores: OrderedMap<Text, i32> = OrderedMap()
    scores["甲"] = 2
    scores["乙"] = 5
    var total = 0
    for (_, score) in scores {
        total += score
    }
    total
}
```

## 值语义与传递方式

集合遵循值语义：把一个集合按值赋给另一个变量后，两者在逻辑上互相独立。只想读取或就地修改原容器时，应通过 `ref` / `inout` 传递位置，或用 `alias` 绑定位置，避免不必要的拷贝。

关于对数组和 Map 执行插删、覆盖、重排与整体替换时已有位置如何变化，见 [位置与别名](places.md)。

接下来读什么：[模块与域](modules.md)。
