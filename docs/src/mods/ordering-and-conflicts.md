# 顺序与冲突

多个补丁选中同一位置时，排序靠前的补丁在外层。外层调用 `next` 时进入内层。下游正常返回后，先执行内层的 `map` 或 `after`，再执行外层的。

## 默认顺序

`width.fox` 中的 `columns` 返回初始列宽。

```fx
module width : sim

fn columns() -> i32 { 12 }
fn main() -> i32 { columns() }
```

扩展 `padding.fox` 在返回值上加 5。

```fx
module padding : sim
use width.columns

patch extra on columns {
    map(n) { n + 5 }
}
```

扩展 `zoom.fox` 将返回值翻倍。

```fx
module zoom : sim
use width.columns

patch double_width on columns {
    map(n) { n * 2 }
}
```

没有额外约束时，补丁按扩展列表顺序排列。同一模块内按声明顺序排列。

```sh
fauxc run width.fox --mod padding.fox --mod zoom.fox --call width.main --frames 0
fauxc run width.fox --mod zoom.fox --mod padding.fox --call width.main --frames 0
```

第一条命令中 `padding.extra` 在外层，得到 `12 * 2 + 5 = 29`。第二条命令中 `zoom.double_width` 在外层，得到 `(12 + 5) * 2 = 34`。两种顺序都合法。

若要求增量始终先于乘法生效，可以使用[可交换的数值修改](adjustments.md)。

## 指定先后关系

在 `padding.extra` 的 `map` 之前加上一行 `order after zoom.double_width`，即可让 `padding.extra` 排在内层。此时两条命令都返回 `34`。

| 约束 | 含义 |
| --- | --- |
| `order before zoom.double_width` | 当前补丁在目标补丁外层 |
| `order after zoom.double_width` | 当前补丁在目标补丁内层 |
| `order after optional zoom.double_width` | 加载 `zoom` 时应用约束，模块缺席时忽略 |

显式约束优先。同一位置上，仍可选择的补丁按扩展顺序和声明顺序排列。若没有 `optional`，缺少目标就是错误。指定了 `optional`，但对应模块已加载且缺少目标时，也会报错。

## 不同位置的顺序

一次调用可以同时受到多个位置的补丁影响。正常进入下游时，先进入整个表达式的补丁，再求实参，然后进入 `at call` 补丁、被调用函数的边界补丁，最后执行函数体。`order` 只能约束同一位置的补丁。

## 组合错误

以下情况无法通过调整扩展列表顺序解决。

- 显式先后关系形成环，或缺少必需的依赖。
- 选择器无法唯一定位，或目标签名、宿主变量与编译时的记录不兼容。
- 新增的 `case` 已被原分支完全覆盖。
- 补丁引入的挂起沿调用链传播到不能挂起的同步边界。

更换主程序版本时，可以先用 [`fauxc compat`](../evolution.md) 检查单个扩展，再按实际加载顺序验证完整组合。
