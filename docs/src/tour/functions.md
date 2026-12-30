# 函数与传递方式

本页介绍函数声明、参数默认值、类型上的函数、四种参数传递方式、函数值与匿名函数以及可选断言。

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
fn clamp_percent(value: i32, high: i32 = 100) -> i32 {
    clamp(value, 0, high)
}

fn demo_defaults() -> i32 {
    let a = clamp_percent(120)           // 使用默认值 high = 100，得到 100
    let b = clamp_percent(120, high: 50) // 具名传参，得到 50
    a + b
}
```

## 类型上的函数

属于某个类型的函数写作 `fn 类型名.函数名(...)`。当第一个参数名为 `self` 时，可以用点号调用（例如 `p.move_by(3, 4)`、`items.push(1)`）；声明在整数、定点数、浮点数、布尔和 `Text` 上的方法同样支持点号调用（例如引入 `std.text.*` 后的 `"示例".len()`）。第一个参数不是 `self` 时按类型名调用（例如 `SaveSlot.custom("slot1")`）：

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

// 只读位置：检查库存时共享原表
fn has_item(items: ref Map<Text, i32>, name: Text, need: i32) -> bool {
    (items[name]? ?? 0) >= need
}

// 可写位置：修改库存表中的数量
fn add_item(items: inout Map<Text, i32>, name: Text, count: i32) {
    items[name] = (items[name]? ?? 0) + count
}

fn transfer(from: inout Map<Text, i32>, to: inout Map<Text, i32>, name: Text, count: i32) -> bool {
    guard let have = from[name]?, have >= count else { return false }
    from[name] = have - count
    add_item(&to, name, count)
    true
}

// 所有权转移：把不可复制的写入票据向下移交
fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, snapshot())
}
```

使用位置传递与所有权移交时，有四条由编译器和运行器共同保障的规则：

- 语法位置：`&` 和 `move` 只能直接写在函数调用的实参前面，不能作为普通表达式单独出现。
- 类型严格匹配：按值传递时 `T` 可以自动抬升为 `T?`，但用 `&x` 交给 `ref` / `inout` 参数、或用 `move x` 交给 `own` 参数时，类型必须完全相同，因为被调者操作的是原槽本身。
- 移交后失效：`move x` 之后不能再使用 `x`。在条件分支里，只要任意一支移交了 `x`，分支之后 `x` 都算已经移交；在循环体内不能 `move` 循环外面声明的变量。
- 重叠检查：同一次调用中显式传入两个指向重叠位置的 `inout` 实参（例如 `transfer(&stock, &stock, "纸张", 1)`）时，若两者是同一个变量、同一个字段或存在包含关系，编译期直接拒绝；涉及数组或表下标时留到运行期进入函数前检查（若补丁用 `next(...)` 换了实参，进入下游前会再检查一次）。位置的完整规则见 [位置与别名](places.md)。

## 函数值与匿名函数

函数可以作为值传递或保存。除了直接传入非泛型、有函数体的具名普通函数（例如 `double`），还可以就地写匿名函数：

- 语法写作 `fn(参数列表) { 函数体 }`，例如 `fn(x: i32) { x * 10 }`、`fn(acc: i32, x: i32) { acc + x }`。参数必须写明类型（也可以写 `ref`、`inout`、`own` 传递方式），不能带默认值；返回类型通常可以省略由函数体或上下文推导，也可以显式写成 `fn(x: i32) -> i32 { x * 10 }`。
- 匿名函数可以捕获外层局部变量，捕获的是创建那一刻的值快照；不能修改捕获到的外层变量，也不能捕获位置（`ref` / `inout` 参数或 `alias`）、票据（`unique struct`）或不逃逸的函数值，也不能在体内写 `yield`。
- 作为形参类型时写作 `fn(参数类型列表) -> 返回类型`（无返回值时省略 `-> 返回类型`，参数类型前可带 `ref` / `inout` / `own`，例如 `fn(ref i32) -> i32`）。调用函数值时按位置传参，不能写参数名。
- 默认的函数类型是纯函数（不能读写会话状态）；若需要读写会话状态，写作 `sim fn(...) -> ...`。

引入 `std.list.*` 后，数组的 `map`、`filter`、`fold`、`find`、`count`、`sort_by` 等方法都通过函数值形参接收回调。

不带 `escaping` 的函数类型（如形参 `f: fn(i32) -> i32`）是不逃逸的：在函数体内只能直接调用它，或者继续传给另一个不逃逸的形参，不能把它存进局部变量、数组或结构体字段，也不能返回。如果函数值需要活过当前调用——例如存进结构体字段、放进数组或模块状态，或者作为返回值返回——类型前必须加上 `escaping`（例如 `escaping fn(i32) -> i32` 或 `escaping sim fn(i32) -> i32`）。

是否能转交，取决于形参声明。比如 `cb: fn(T) -> T` 明确承诺只在调用期间借用回调，而 `x: T`、`x: Self` 或 `x: T.Item` 允许保存值，即使本次推导出的类型恰好是函数，也不能接收借来的回调。在调用点的 `around` 中，`next` 可以在类型相同的这类普通值参数之间调换原实参，但不能换入从宿主或其他形参借来的回调。

```fx
// fn_values.fox
module demo.fn_values : sim
use std.list.*

struct Handler {
    run: escaping fn(i32) -> i32
}

fn double(x: i32) -> i32 { x * 2 }

fn apply(x: i32, f: fn(i32) -> i32) -> i32 {
    f(x)
}

fn make_adder(bias: i32) -> escaping fn(i32) -> i32 {
    fn(x: i32) { x + bias }
}

fn demo() -> i32 {
    let xs: [i32] = [1, 2, 3]
    let scaled = xs.map(fn(x: i32) { x * 10 })
    let total = scaled.fold(0, fn(acc: i32, x: i32) { acc + x })

    let a = apply(4, double)
    let h1 = Handler { run: double }
    let h2 = Handler { run: make_adder(5) }
    total + a + h1.run(3) + h2.run(3)
}
```

直接写在实参位置上的匿名函数或具名函数会自动匹配不逃逸的形参（如 `xs.map(fn(x: i32) { x * 10 })` 和 `apply(4, double)`）；单独绑定到 `let` 的函数值默认带有 `escaping`，既可以存进 `Handler.run` 字段，也可以传给不逃逸的 `fn(...)` 形参；反过来，不逃逸的函数值不能用在需要 `escaping` 的地方。运行 `fauxc run fn_values.fox --call demo.fn_values.demo --frames 0` 返回 `82`（`60 + 8 + 6 + 8`）。

## 可选断言：`pure`、`touches`、`nosuspend`

一个函数读写了哪些状态、会不会挂起、是不是纯计算，由编译器从函数体自动推导，不强制手写。作者可以把其中几项写成签名末尾的断言让编译器检查：

- `pure`：断言这段源码自身不读写会话状态也不发效果（如上面的 `manhattan`）。
- `touches ...`：断言这段源码自身只接触列出的状态，例如 `fn advance_clock() touches clock { clock.tick += 1 }`。
- `nosuspend`：标记必须当场同步返回的外部回调边界。

`pure` 和 `touches` 只约束函数自身的代码。补丁可以引入新的读写，此时依赖原有断言的原生代码可能失效。若补丁引入的 `yield` 沿调用链传播到标记了 `nosuspend` 的同步回调，装载会失败并报告调用路径。

检查源码时会沿普通调用、递归调用和实际用到的默认实参追踪状态。下标操作也会计入它所指向的状态根。对没有函数体的 `extern fn`，这些断言由宿主承诺，编译器无法核验外部实现。如果调用的外部函数缺少相应契约，或通过 `sim fn` 间接调用而无法确定状态范围，编译器会拒绝无法证明的断言。

外调效果和会话状态读写分开检查。普通 `fn(...)` 类型的回调不能通过具名函数、匿名函数或补丁间接执行未声明 `pure` 的外调。需要访问外部服务的回调可以使用 `sim fn(...)`。例如 `fn read(n:i32 = clock())->i32 { n }` 只在省略实参时调用 `clock()`，把 `read(5)` 放在普通回调里仍然合法。迁移执行期间禁止实际进入宿主服务，包括带有 `pure` 承诺的服务。

下一节为[控制流](control-flow.md)。
