# 泛型

本页介绍 Faux 的泛型函数、泛型类型参数以及派生功能的基本思路。

## 泛型函数与类型参数

函数和类型上的函数可以在名字后面用尖括号 `<T>` 声明类型参数。例如标准库 `std.core` 中的比较、格式化与数组操作：

```fx
extern fn abs<T>(x: T) -> T
extern fn min<T>(a: T, b: T) -> T
extern fn max<T>(a: T, b: T) -> T
extern fn clamp<T>(x: T, low: T, high: T) -> T
extern fn format<T>(value: T, digits: i32 = 0) -> Text

extern fn Array.len<T>(self: ref [T]) -> u64
extern fn Array.first<T>(self: ref [T]) -> T?
extern fn Array.push<T>(self: inout [T], item: T)
```

普通函数同样可以声明类型参数。调用泛型函数时，类型参数通常由实参推导，不需要显式写出：

```fx
module demo.generics : sim

fn first_or<T>(items: ref [T], fallback: T) -> T {
    items.first() ?? fallback
}

fn demo() -> i32 {
    let scores: [i32] = [10, 20, 30]
    let top = first_or(&scores, 0)
    clamp(top + 5, 0, 100)
}
```

内建集合、注册表编号与包装类型也使用尖括号传类型实参，例如 `Map<Id<Items>, i32>`、`OrderedMap<Text, i32>`、`Wrap<u64>`、`Sat<i32>`。嵌套类型参数末尾的 `>>` 会正确拆分为两个右尖括号，不需要在中间加空格。

## 边界与派生方式

Faux 的泛型体系刻意保持轻量，不包含高阶类型、重叠特化或宏。序列化、相等比较、哈希与检查器等派生能力通过读取只读类型结构描述的普通泛型函数实现，并在织入完成后特化，因此无论模组为结构体扩展了多少字段，这些派生逻辑都能自动覆盖新增字段且保持稳定的函数节点身份。

接口声明与带约束的类型参数目前尚未提供。

接下来读什么：[故障与可选值](faults.md)。
