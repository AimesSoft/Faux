# 函数与传递方式

本页介绍函数声明、参数默认值、类型上的函数、四种参数传递方式以及可选断言。

## 函数声明与默认值

函数用 `fn` 声明，参数和返回值都必须显式写类型；没有返回值时省略 `-> 类型`。代码块最后一个表达式的值就是返回值，提前返回用 `return`。

```fx
module demo.functions : sim

struct Point { x: i32, y: i32 }

fn manhattan(a: Point, b: Point) -> i32 pure {
    abs(a.x - b.x) + abs(a.y - b.y)
}
```

Faux 不支持按参数类型重载：同一个模块里，一个名字唯一对应一个函数，确保补丁和选择器能无歧义地寻址。

参数可以带默认值；调用时可以按位置传参，也可以用 `参数名: 值` 具名传参：

```fx
fn clamp_score(value: i32, high: i32 = 100) -> i32 {
    clamp(value, 0, high)
}

fn demo_defaults() -> i32 {
    let a = clamp_score(120)           // 使用默认值 high = 100，得到 100
    let b = clamp_score(120, high: 50) // 具名传参，得到 50
    a + b
}
```

## 类型上的函数

属于某个类型的函数写作 `fn 类型名.函数名(...)`。当第一个参数名为 `self` 时，可以用点号调用（例如 `p.move_by(3, 4)`、`items.push(1)`）；声明在整数、定点数、浮点数、布尔和 `Text` 上的方法同样支持点号调用（例如引入 `std.text.*` 后的 `"潮汐".len()`）。第一个参数不是 `self` 时按类型名调用（例如 `SaveSlot.custom("slot1")`）：

```fx
fn Point.move_by(self: inout Point, dx: i32, dy: i32) {
    self.x += dx
    self.y += dy
}

fn demo_method() -> Point {
    var p = Point { x: 1, y: 2 }
    p.move_by(3, 4)
    p
}
```

## 四种参数传递方式

Faux 把参数传递给函数的方式明确分成四种，声明处和调用处都要写出对应标记：

| 参数声明 | 调用写法 | 含义 |
| :--- | :--- | :--- |
| `x: T` | `f(v)` | 默认方式：求值时取一份值快照 |
| `x: ref T` | `f(&p)` | 只读位置：指向原处但不允许修改，避免拷贝大集合 |
| `x: inout T` | `f(&p)` | 可写位置：函数内的修改直接作用于原槽 |
| `x: own T` | `f(move v)` | 所有权转移：把值或不可复制资源移交给被调者，调用方此后不再持有 |

以下是三种非默认传递方式的完整示例：

```fx
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

// 只读位置：检查背包库存时不复制 Map
fn has_item(items: ref Map<Text, i32>, name: Text, need: i32) -> bool {
    (items[name]? ?? 0) >= need
}

// 可写位置：直接修改背包里的数量
fn add_item(items: inout Map<Text, i32>, name: Text, count: i32) {
    items[name] = (items[name]? ?? 0) + count
}

fn transfer(from: inout Map<Text, i32>, to: inout Map<Text, i32>, name: Text, count: i32) -> bool {
    guard let have = from[name]?, have >= count else { return false }
    from[name] = have - count
    add_item(&to, name, count)
    true
}

// 所有权转移：把不可复制的存档票据向下移交
fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, snapshot())
}
```

使用位置传递与所有权移交时，有四条由编译器和运行器共同保障的规则：

- 语法位置：`&` 和 `move` 只能直接写在函数调用的实参前面，不能作为普通表达式单独出现。
- 类型严格匹配：按值传递时 `T` 可以自动抬升为 `T?`，但用 `&x` 交给 `ref` / `inout` 参数、或用 `move x` 交给 `own` 参数时，类型必须完全相同，因为被调者操作的是原槽本身。
- 移交后失效：`move x` 之后不能再使用 `x`。在条件分支里，只要任意一支移交了 `x`，分支之后 `x` 都算已经移交；在循环体内不能 `move` 循环外面声明的变量。
- 重叠检查：同一次调用中显式传入两个指向重叠位置的 `inout` 实参（例如 `transfer(&bag, &bag, "药水", 1)`）时，若两者是同一个变量、同一个字段或存在包含关系，编译期直接拒绝；涉及数组或表下标时留到运行期进入函数前检查（若补丁用 `next(...)` 换了实参，进入下游前会再检查一次）。位置的完整规则见 [位置与别名](places.md)。

## 可选断言：`pure`、`touches`、`nosuspend`

一个函数读写了哪些状态、会不会挂起、是不是纯计算，由编译器从函数体自动推导，不强制手写。作者可以把其中几项写成签名末尾的断言让编译器检查：

- `pure`：断言这段源码自身不读写会话状态也不发效果（如上面的 `manhattan`）。
- `touches ...`：断言这段源码自身只接触列出的状态，例如 `fn advance_clock() touches clock { clock.tick += 1 }`。
- `nosuspend`：标记必须当场同步返回的外部回调边界。

`pure` 和 `touches` 只约束这段源码自己，不阻止模组补丁往里加入新的读写；当补丁打破这一事实时，失效的是依赖该前提的预编原生版本，而不是拒绝模组。`nosuspend` 则是硬边界：如果模组向其下游注入了 `yield` 并沿调用链传播到此处，加载时会报错并给出完整路径。

接下来读什么：[控制流](control-flow.md)。
