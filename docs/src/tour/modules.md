# 模块与域

本页介绍 Faux 的模块声明、导入方式、自动引入的基础模块，以及各计算域的规则。

## 模块声明

每个 `.fx` 文件定义一个唯一模块，文件第一条声明必须是 `module 路径 : 域`：

```fx
module game.combat : sim

fn take_damage(hp: i32, amount: i32) -> i32 {
    max(0, hp - amount)
}

fn heal(hp: i32, amount: i32) -> i32 {
    hp + amount
}
```

同一个程序里不能有两个文件声明相同的模块路径。模块路径用点号分层（如 `game.items`、`game.combat`、`std.shell`），同时也是补丁和选择器引用该模块内声明的稳定命名空间。

## 导入：`use`

`use` 语句紧跟在 `module` 之后，有四种常见写法。假设另有一个定义物品的模块 `game.items`：

```fx
module game.items : sim

struct Item { name: Text, price: i32 }
```

在 `game.main` 里可以按以下四种形式引入声明：

```fx
module game.main : sim
use game.items.*                    // 引入该模块的全部顶层声明
use game.combat.{take_damage, heal} // 按名引入多个声明
use std.shell                       // 引入模块本身，后续通过 shell.save_ticket(...) 访问
use game.combat.take_damage         // 引入单个声明，后续直接使用 take_damage
```

标准库放在 `std/` 下，各模块用法见 [标准库](../reference/std.md)；绘制和输入接口不在标准库里，由各自外壳提供。其中 `std.core` 会自动引入到所有模块，因此 `TypeIndex`、`abs`、`min`、`max`、`clamp`、`floor`、`sin_turns`、`cos_turns`、`format`、`print` 以及 `Array`、`Map`、`OrderedMap`、`Set` 的基础方法不需要手动 `use`。其余模块（如游戏框架 `std.game`、外壳服务 `std.shell`，以及 `std.math`、`std.text`、`std.random` 等二十个用 Faux 写的模块）在文件开头写 `use` 即可使用。`fauxc` 等工具会按 `use` 自动补齐用到的标准库模块及其依赖，命令行不必列出 `std/` 下的文件；没有 `use` 到的模块不装载也不编译，命令行若显式传入某个标准库模块文件则覆盖内置版本。

## 模块所在的域

冒号后面声明模块所属的计算域，模块里的声明都处于这个域中。Faux 区分三个计算域，此外标准库等跨域公共模块可声明为 `: any`：

| 域 | 用途 | 规则 |
| :--- | :--- | :--- |
| `sim` | 核心逻辑与状态模拟 | 会话状态可读可写；严格确定性，状态全部是值；整数默认检查溢出，无依据小数字面量默认为 `fix`，浮点使用严格数值 |
| `view` | 渲染、叠加层、界面面板与表现效果 | 只读上一步已提交的状态快照，不能修改会话状态；允许宽松浮点，无依据小数字面量默认为 `f32`；出错不影响模拟 |
| `gpu` | 面向 GPU 着色器的批量计算或渲染 | 不能访问会话状态；无依据小数字面量必须显式写出类型；加载期转译为平台着色器 |
| `any` | 供各域共用的基础函数（如 `std.core`、`std.math` 等标准库模块） | 不能访问会话状态；无依据小数字面量必须显式写出类型；被哪个域调用就遵循该域的数值语义 |

在 `: any` 和 `: gpu` 模块中，不能访问会话状态，不带上下文依据的小数字面量必须显式标明类型：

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

Faux 不设单独的 `pure` 域。一个函数不读写会话状态只是它的性质，可以用 `pure` 断言让编译器核验，而不是换一个域。

关于 `sim` 与 `view` 的协作方式，见 [模拟域与表现域](../game/sim-and-view.md)。

接下来读什么：[泛型与接口](generics.md)。
