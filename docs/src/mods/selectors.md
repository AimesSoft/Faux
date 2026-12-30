# 选择器与宿主变量

`patch 名称 on 函数 at 选择器` 修改函数体中的指定位置。选择器在编译扩展时解析，默认必须恰好命中一处。

## 选择一次调用

`sizes.fox` 在 `total` 中调用两次 `block`。第一次计算头部大小，第二次计算数据部分的大小。

```fx
module sizes : sim

fn block(n: i32) -> i32 { n * 4 }

fn total(n: i32) -> i32 {
    let header = block(2)
    let data = block(n)
    #sum (header + data)
}

fn main() -> i32 { total(3) }
```

扩展 `mirror.fox` 只修改第二次调用，并读取当前函数中的局部变量 `header`。

```fx
module mirror : sim
use sizes.total

patch repeat_header on total at call block[2] {
    around(n) -> i32 { next(n) + host.header }
}
```

```sh
fauxc run sizes.fox --mod mirror.fox --call sizes.main --frames 0
```

第一次调用返回 `8`。第二次调用的原结果是 `12`，补丁再加上 `host.header` 的值 `8`。`main` 返回 `28`。

调用序号从 1 开始。只写 `at call block` 会匹配两处，编译器报错。选择器中的名字按目标模块解析，因此扩展只需导入 `total`。方法调用要写类型名，例如 `at call Buffer.size`。

### 调用与表达式

进入 `at call` 补丁时，实参已经求值。跳过 `next` 不会撤销实参的副作用，重复调用 `next` 也不会重复求值原实参表达式。

`around` 的参数按被调用函数的声明顺序排列，包括方法接收者和调用处省略的默认参数。每个参数保留本次调用的具体类型及传递方式。

`at expr` 选中整个表达式。跳过 `next()` 会跳过所有子表达式，调用两次 `next()` 则重新求值两次。

## 宿主变量

`host.x` 引用目标位置可见的参数或局部变量。编译器检查其作用域、类型和访问方式。例如，前面的补丁可以读取 `host.header`，但在 `data` 的初值表达式中还不能读取 `host.data`。

补丁可按原变量的约束读写或转交其位置，不能直接 `move host.x`。需要接收所有权时，可以选中原本接收该值的调用，通过补丁参数取得它。

## 具名锚点

在表达式前写 `#名称` 标记锚点。用括号指定标记范围。扩展 `padding.fox` 修改前例中 `#sum` 标记的整个加法表达式。

```fx
module padding : sim
use sizes.total

patch extra on total at expr #sum {
    map(n) { n + 1 }
}
```

同时加载 `mirror.fox` 和 `padding.fox` 后，`sizes.main` 返回 `29`。

语句锚点写作 `#名称: 语句`。例如，`#read: let data = block(n)` 标记整条声明，`at #read` 选中这条语句。`next()` 在这里执行语句，不返回值。包装 `let` 时，每条正常路径都必须恰好执行一次 `next()`，以保证后续代码能访问该变量。只改初值时可写 `at init data`。

## 结构路径

表达式没有具名锚点时，可以按语法结构定位。路径中的 `>` 表示直接子节点，`..` 匹配零层或多层。函数路径默认从函数体顶层开始。`..` 不能放在末尾。

| 选择器 | 目标 |
| --- | --- |
| `at .. > lit 2` | 任意深度的字面量 `2` |
| `at if > then > call max > arg 2` | 顶层 `if` 的真分支中，调用 `max` 时的第二个实参 |
| `at .. > binary +` | 加法表达式 |
| `at init data` | 局部变量 `data` 的初值 |
| `at match Mode` | 匹配枚举 `Mode` 的表达式，可配合 `case` 增加分支 |

同一步有多个候选时，在该步后写 `#序号` 区分，例如 `call max #2 > arg 1`。序号从 1 开始。匹配结果不唯一时，编译器会列出候选路径。

## 版本变化

编译器在织入补丁和常量折叠之前绑定选择器。某个扩展新增的调用不会改变其他扩展在原函数中匹配到的调用序号。

制品记录目标身份、签名及使用的宿主变量。加载器按这些记录检查目标。跨版本加载时，旧身份必须能沿版本记录唯一对应到新身份。目标已删除或拆分成多个候选时，检查失败。详见[版本兼容性](../evolution.md)。

下一节 [扩展结构与枚举](extending-types.md)
