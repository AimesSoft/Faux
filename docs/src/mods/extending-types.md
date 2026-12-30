# 扩展结构与枚举

`extend` 可以为已有结构增加字段，也可以为枚举增加变体。加载器先合并类型定义，再织入代码补丁。

## 原有定义

`printer.fox` 定义了页面宽度和两种边距设置。

```fx
module printer : sim

struct Page { width: i32 }
enum Margin { None, Pixels(i32) }

fn setting() -> Margin { Margin.None }

fn pixels(m: Margin) -> i32 {
    match m {
        Margin.None => 0
        Margin.Pixels(n) => n
    }
}

fn usable(page: Page) -> i32 {
    page.width - 2 * pixels(setting())
}

fn main() -> i32 {
    usable(Page { width: 100 })
}
```

## 增加字段和变体

扩展 `layout.fox` 为页面增加装订宽度，并允许用毫米指定边距。例中约定每毫米按 4 像素换算。

```fx
module layout : sim
use printer.{Page, Margin, setting, usable}

extend Page { binding: i32 = 6 }
extend Margin { Millimeters(n: i32) else Margin.Pixels(n * 4) }

patch margin on setting {
    replace() { Margin.Millimeters(2) }
}

patch binding_width on usable {
    around(page) -> i32 { next(page) - page.binding }
}
```

```sh
fauxc run printer.fox --mod layout.fox --call printer.main --frames 0
```

`Page { width: 100 }` 按新增字段的默认值补齐 `binding: 6`。原函数 `pixels` 没有处理 `Millimeters` 的分支，因此使用 `else` 指定的 `Pixels(8)`。可用宽度为 `100 - 2 * 8 - 6 = 78`。

新增字段必须有默认值。它和原字段一样，参与复制和相等性比较。要扩展模块状态中的记录，`extend` 的目标是记录类型名。

## 为指定的 match 增加分支

`else` 的回退表达式必须是纯转换，不能依赖运行期状态。转换结果只用于继续匹配。原值仍然是 `Margin.Millimeters(2)`。

如果某处 `match` 需要单独处理新变体，可以加入 `case`。以下扩展 `wide.fox` 在 `pixels` 中改用每毫米 5 像素的换算规则。

```fx
module wide : sim
use printer.{Margin, pixels}

patch precise on pixels at match Margin {
    case Margin.Millimeters(n) { n * 5 }
}
```

```sh
fauxc run printer.fox --mod layout.fox --mod wide.fox --call printer.main --frames 0
```

这次结果为 `100 - 2 * 10 - 6 = 74`。

匹配时，输入只求值一次。先尝试原有分支，再尝试补丁增加的分支。都未匹配时才计算回退表达式，并用它的结果继续匹配。原分支已完全覆盖新增模式时，编译器会拒绝该补丁。

下一节 [可交换的数值修改](adjustments.md)
