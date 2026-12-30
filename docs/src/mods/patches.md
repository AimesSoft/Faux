# 函数补丁

`patch 名称 on 函数` 修改指定函数的行为。省略选择器时，所有进入该函数的调用都经过补丁。

## 包装函数

`buffer.fox` 定义了一个按字节计算缓冲区大小的函数。

```fx
module buffer : sim

fn size(rows: i32) -> i32 { rows * 8 }
fn main() -> i32 { size(3) }
```

扩展 `header.fox` 为非空缓冲区预留 16 字节的头部。

```fx
module header : sim
use buffer.size

patch reserve on size {
    around(rows) -> i32 {
        if rows == 0 { return 0 }
        next(rows) + 16
    }
}
```

```sh
fauxc run buffer.fox --mod header.fox --call buffer.main --frames 0
```

`main` 返回 `40`。`next(3)` 得到 `24`，补丁再加上 `16`。

`next` 调用同一位置的下一层补丁。没有下一层时执行原函数。直接调用 `size` 会从最外层重新进入，包括当前补丁，可能造成递归。

`around` 可以跳过下游、改传实参或多次调用 `next`。每次调用都要满足原有参数类型与传递方式。以 `own` 传出的值不能再次使用。`next` 只能在当前补丁内调用，不能保存或返回。

## 其他写法

| 形式 | 行为 |
| --- | --- |
| `before { ... }` | 先执行补丁，再按原参数调用下游 |
| `after { ... }` 或 `after(r) { ... }` | 下游正常返回时执行，保留原结果 |
| `map(r) { ... }` | 接收下游返回值，产生同类型的新结果 |
| `replace(params...) { ... }` | 直接给出结果，跳过下游 |

`before` 和 `after` 不能写 `return`。在 `around`、`replace`、`map` 和 `case` 中，`return` 交回当前补丁的结果。补丁中的 `break`、`continue` 只能作用于补丁内的循环。

## 条件

在 `on` 前加 `when 条件`，可以只在条件为真时应用补丁。条件必须是 `bool` 表达式，不能修改状态。条件为假时直接进入下一层。

例如在 `align.fox` 中把非空缓冲区的长度向上取整到 16 字节的倍数。

```fx
module align : sim
use buffer.size

patch align_size when true on size {
    map(n) { ((n + 15) / 16) * 16 }
}
```

```sh
fauxc run buffer.fox --mod align.fox --mod header.fox --call buffer.main --frames 0
```

`align_size` 接收 `reserve` 的结果 `40`，返回 `48`。多个补丁的次序见[顺序与冲突](ordering-and-conflicts.md)。

## 区分同名方法和成员

`row.n` 读取字段，`row.n()` 调用方法。两者同名时，在 `on` 后面用完整地址分别选择它们。假设 `cart` 模块中定义了记录 `Row`，字段 `n` 默认为 `1`，方法 `Row.n` 返回 `self.n + 10`。

```fx
module change : sim
patch reset on cart.Row.#member.n { map(n) { n + 2 } }
patch compute on cart.#method.Row.n { map(n) { n + 3 } }
```

此时 `Row{}` 的字段值是 `3`，调用方法得到 `16`。选择字段默认值或变体回退表达式时，写类型所在模块与类型名，再写 `#member` 和成员名。选择方法时，写方法的声明模块，再写 `#method` 和声明上的完整方法名。这两个标记只用于补丁目标，补丁体仍按所在模块的可见性规则检查。

## 修改注册表条目

补丁也可以选中静态登记的条目。例如，对[扩展注册表](first-mod.md)中的 `Formats.txt` 使用 `map(entry)`，可以返回 `entry with { suffix: ".text" }`。补丁在数据阶段生效，条目标识保持不变。由生成器动态计算名称的条目无法按静态名称选中。

下一节 [选择器与宿主变量](selectors.md)
