# 泛型与接口

本页介绍 Faux 的泛型函数、接口与实现，以及常量泛型参数。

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
    let samples: [i32] = [10, 20, 30]
    let top = first_or(&samples, 0)
    clamp(top + 5, 0, 100)
}
```

内建集合、注册表编号与包装类型也使用尖括号传类型实参，例如 `Map<Id<Commands>, i32>`、`OrderedMap<Text, i32>`、`Set<Text>`、`Wrap<u64>`、`Sat<i32>`。嵌套类型参数末尾的 `>>` 会正确拆分为两个右尖括号，不需要在中间加空格。

## 接口、约束与常量泛型

接口用 `interface` 声明，可包含方法签名、单层关联类型（`type`）以及关联位置（`alias`，见 [类型下标与声明形式](type-index-and-forms.md)）；实现写作 `impl 接口 for 类型`：

```fx
module demo.interfaces : sim

interface Ordered {
    fn less(self, other: Self) -> bool
}

struct Sample { value: i32 }

impl Ordered for Sample {
    fn less(self, other: Sample) -> bool {
        self.value < other.value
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
    let samples: [Sample] = [Sample { value: 30 }, Sample { value: 10 }, Sample { value: 20 }]
    if let s = smallest(&samples) { s.value } else { 0 }
}
```

运行 `fauxc run interfaces.fox --call demo.interfaces.demo --frames 0` 返回 `10`。

空接口（如 `interface Tag {}`）常用来标记一类参与泛型约束的类型，实现时写 `impl Tag for MyType {}`。接口中也可以声明单层关联类型，例如：

```fx
interface Iterator {
    type Item
    fn next(self: inout Self) -> Item?
}
```

任何模块都可以给任何类型实现任何接口。每次实例化时，接收者类型完全相符的非泛型实现优先。没有这样的实现时，再匹配泛型实现。在同一优先级找到多个实现会报冲突，不能依靠模块顺序消除歧义。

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

例如，已有 `impl<T> Score for [T]` 时，新增 `impl Score for [i32]` 会改变 `[i32]` 方法调用的选择。`[bool]` 仍使用泛型实现。两个重叠的泛型实现之间暂不按约束强弱排序。Faux 暂不支持高阶类型。

下一节为[模块状态](module-state.md)。
