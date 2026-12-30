# 模块与域

每个 `.fox` 文件定义一个模块。文件第一条声明指定模块路径和计算域。

```fx
module billing.balance : sim

fn debit(balance: i32, amount: i32) -> i32 {
    max(0, balance - amount)
}

fn credit(balance: i32, amount: i32) -> i32 {
    balance + amount
}
```

同一程序中，模块路径必须唯一。路径用点号分层。补丁和选择器可以用完整路径引用声明，例如 `billing.balance.debit`。

## 导入声明

`use` 写在 `module` 之后。假设还有一个声明账单类型的模块。

```fx
module billing.invoice : sim

struct Invoice { customer: Text, total: i32 }
```

下面的模块引入了 `billing.invoice` 的全部顶层声明，并从 `billing.balance` 选择了两个函数。

```fx
module billing.app : sim
use billing.invoice.*
use billing.balance.{debit, credit}

fn pay(balance: i32, invoice: Invoice) -> i32 {
    debit(balance, invoice.total)
}
```

只需要一个函数时，可以写 `use billing.balance.debit`。也可以用 `use billing.balance` 引入模块，再通过 `balance.debit(...)` 调用。

## 标准库导入

所有模块自动引入 `std.core`。其中包括 `TypeIndex`、`abs`、`min`、`max`、`clamp`、`format`、`print` 以及内建集合的基础方法。

其他模块按需导入。例如，`use std.text.*` 引入文本处理方法。`fauxc` 会补齐导入的标准库模块及其依赖，无需在命令行中列出文件路径。显式传入标准库模块文件时，该文件会覆盖同名的内置版本。参见[标准库](../reference/std.md)。

## 计算域

模块中的声明均属于该模块指定的计算域。域决定能否访问会话状态，以及部分数值运算的规则。

| 域 | 状态访问 | 数值规则 |
| :--- | :--- | :--- |
| `sim` | 可以读写会话状态 | 采用严格数值语义。无上下文的小数字面量默认为 `fix` |
| `view` | 只读已提交的状态 | 允许宽松浮点运算。无上下文的小数字面量默认为 `f32` |
| `gpu` | 不能访问会话状态 | 小数字面量需要类型上下文或显式类型。当前尚未实现着色器转译 |
| `any` | 不能访问会话状态，可供其他域调用 | 小数字面量需要类型上下文或显式类型。调用时遵循调用方所在域的数值语义 |

```fx
module demo.math : any

fn double_fix(x: fix) -> fix {
    x * fix(2)
}
```

```fx
module demo.shader : gpu

fn scale_f32(x: f32) -> f32 {
    let factor: f32 = 2.0
    x * factor
}
```

`pure` 是函数断言，用于检查函数自身是否读取或写入会话状态、产生效果。参见[函数与传递方式](functions.md)。

下一节为[泛型与接口](generics.md)。
