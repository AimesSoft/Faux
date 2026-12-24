# 泛型与接口

本页介绍 Faux 的泛型函数、接口与实现、常量泛型参数以及派生功能的基本思路。

## 泛型函数与类型参数

函数和类型上的函数可以在名字后面用尖括号 `<T>` 声明类型参数。例如标准库 `std.core` 中的比较、格式化与数组操作：

```fx
extern fn abs<T>(x: T) -> T
extern fn min<T>(a: T, b: T) -> T
extern fn max<T>(a: T, b: T) -> T
extern fn clamp<T>(x: T, low: T, high: T) -> T
extern fn format<T>(value: T, digits: i32 = 0) -> Text

extern fn Array.len<T>(self: ref [T]) -> i32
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

内建集合、注册表编号与包装类型也使用尖括号传类型实参，例如 `Map<Id<Items>, i32>`、`OrderedMap<Text, i32>`、`Set<Text>`、`Wrap<u64>`、`Sat<i32>`。嵌套类型参数末尾的 `>>` 会正确拆分为两个右尖括号，不需要在中间加空格。

## 接口、约束与常量泛型

接口用 `interface` 声明，可包含方法签名、单层关联类型（`type`）以及关联位置（`alias`，见 [类型下标与声明形式](type-index-and-forms.md)）；实现写作 `impl 接口 for 类型`：

```fx
module demo.interfaces : sim

interface Ordered {
    fn less(self, other: Self) -> bool
}

struct Score { points: i32 }

impl Ordered for Score {
    fn less(self, other: Score) -> bool {
        self.points < other.points
    }
}

fn smallest<T: Ordered>(xs: ref [T]) -> T? {
    guard let first = xs.first() else { return none }
    var best = first
    for item in xs {
        if item.less(best) {
            best = item
        }
    }
    best
}

fn demo() -> i32 {
    let scores: [Score] = [Score { points: 30 }, Score { points: 10 }, Score { points: 20 }]
    if let s = smallest(&scores) { s.points } else { 0 }
}
```

运行 `fauxc run std/core.fx interfaces.fx --call demo.interfaces.demo --frames 0` 返回 `10`。

空接口（如 `interface Tag {}`）常用来标记一类参与泛型约束的类型，实现时写 `impl Tag for MyType {}`。接口中也可以声明单层关联类型，例如：

```fx
interface Iterator {
    type Item
    fn next(self: inout Self) -> Item?
}
```

任何模块都可以给任何类型实现任何接口；如果两个模块为同一对（接口，类型）都写了实现，装载时会直接报冲突。

泛型参数列表也支持数值常量形参（`const N: i32`），常用于处理不同长度的定长数组 `[T; N]`；调用时既可由实参推导，也可以用 `::<...>` 显式指定常量实参：

```fx
module demo.const_generics : sim

struct Window { samples: [i32; 3] }
var win: Window = default

fn first<T, const N: i32>(xs: ref [T; N]) -> T {
    xs[0]
}

fn demo() -> i32 {
    win.samples[0] = 7
    first::<3>(&win.samples)
}
```

## 边界与派生方式

Faux 的泛型体系保持轻量，不包含高阶类型、重叠特化或宏。序列化、相等比较、哈希与检查器等派生能力通过读取只读类型结构描述的普通泛型函数实现，并在织入完成后特化，因此无论模组为结构体扩展了多少字段，这些派生逻辑都能覆盖新增字段且保持稳定的函数节点身份。

接下来读什么：[模块状态](module-state.md)。
