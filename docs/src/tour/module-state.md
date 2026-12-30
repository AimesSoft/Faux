# 模块状态

本页介绍模块顶层的 `var` 状态声明、跨模块访问、提交与回滚、按类型参数分立保存的泛型状态，以及装载期初值和 `default` 的求值规则。

## 声明与读写模块状态

函数体内的 `var` 声明局部变量，模块顶层的 `var` 声明会话状态根。同一会话中的多次调用可以读写这个状态。

模块级 `var` 必须写出类型和初值，可以保存结构体、基础数值、定长数组或集合。结构体初值既可以显式构造，也可以写 `= default`（有默认值的字段取声明的默认值，其余字段取零值）：

```fx
module demo.state : sim

struct Counter {
    value: i32
    limit: i32 = 100
}

var primary: Counter = default
var backup: Counter = Counter { value: 10 }
var step: i32 = 1

fn advance() -> i32 {
    primary.value = min(primary.limit, primary.value + step)
    backup.value += step
    primary.value + backup.value
}
```

状态根的名字与承载数据的结构体类型各自独立。上面的 `primary` 和 `backup` 同为 `Counter` 类型，但在会话里是两份互不干扰的状态。

## 跨模块访问

模块级 `var` 按普通模块成员解析：其他模块可以通过 `use` 引入，也可以用带模块前缀的全名访问。对模块状态及其内部字段取位置（`alias` 与 `&`）的规则与局部变量完全一致：

```fx
module demo.state_use : sim
use demo.state.{Counter, primary, step}

fn reset(c: inout Counter) {
    c.value = 0
}

fn run() -> i32 {
    alias current = primary
    current.value += step
    reset(&demo.state.backup)
    current.value
}
```

## 提交、回滚与扩展

所有模块的顶层 `var` 一起构成当前会话的状态：

- 一次执行步发生运行时故障时，本步对所有模块状态的写入一并回滚。
- 保存会话状态时，普通 `var` 会写入存档，`transient var` 只保存在当前会话。
- `extend` 可以给状态的结构体类型增加字段，目标写类型名。`patch` 可以调整状态根的初值，也可在函数补丁里读写状态。

下面的扩展给 `Counter` 增加字段 `tag`，并把 `step` 的初值乘以 2。

```fx
module double_step : sim
use demo.state.{Counter, step}

extend Counter {
    tag: i32 = 8
}

patch faster on step {
    scale 2
}
```

装载 `double_step` 后首次调用 `demo.state.advance`，`step` 的初值变为 `2`，`primary.value` 变为 `2`，`backup.value` 变为 `12`，`advance()` 返回 `14`（不加载扩展时返回 `12`），且 `primary.tag` 与 `backup.tag` 均自动补齐为 `8`。

## 临时状态

```fx
transient var held: bool = false
var steps: i32 = 0
```

`held` 和 `steps` 都跨步保留，故障时一起回滚。保存时只写入 `steps`。在同一进程中读档也会把 `held` 恢复为装载时求得的初值 `false`，不会重新运行 `setup`。

读旧档时，如果同名状态现在是 `transient`，加载器会跳过旧值并给出警告。反向修改时，旧档中缺少普通状态根仍会导致读档失败。

## 泛型状态

模块级 `var` 可以带类型形参，必要时加上接口约束：

```fx
module demo.generic_state : sim

interface Item {}
struct Sample { n: i32 }
struct Flag { ok: bool }
impl Item for Sample {}
impl Item for Flag {}

var uses<T: Item>: i32 = 0
var values<T: Item>: Map<i32, T> = Map()

fn record<T: Item>(key: i32, item: T) {
    uses<T> += 1
    values<T>[key] = item
}

fn demo() -> i32 {
    record(1, Sample { n: 10 })
    record(2, Sample { n: 20 })
    record(1, Flag { ok: true })
    let second = if let s = values<Sample>[2]? { s.n } else { 0 }
    uses<Sample> * 100 + uses<Flag> * 10 + second
}
```

单态化时，程序实际到达的每一个具体类型实参都会得到一份独立的状态根：`uses<Sample>` 与 `uses<Flag>`、`values<Sample>` 与 `values<Flag>` 各自独立，互不影响，并按限定根名和具体类型分别存入存档。运行 `fauxc run generic_state.fox --call demo.generic_state.demo --frames 0` 返回 `230`（`2 * 100 + 1 * 10 + 20`）。

库常用泛型状态为不同类型分别建表（例如按类型保存缓存或索引），再结合下一页的类型下标提供统一的访问写法。

## 初值与默认值

模块级 `var`、`const` 以及结构体字段的默认值，都可以写任意不读取会话状态的表达式，包括别的常量、函数调用（包含泛型函数和匿名函数）、集合字面量，以及 `rng(7)`、`sqrt(2.0)` 等标准库函数。如果初值直接或间接读取了任何模块级 `var` 状态，编译时会报错。

这些初值都在装载期、合入所有扩展之后求值。因此，一旦某个扩展修改了一个常量或函数，所有用到它的常量、字段默认值和模块级 `var` 初值都会随之变化。

`default` 只能写在模块级 `var` 的初值处（结构体中有默认值的字段取声明的默认值，其余字段取零值）；在其他位置（例如函数体内构造局部变量）必须写出具体的值，不能写 `default`，结构体中有默认值的字段可以直接省略。

下面的例子在常量、字段默认值和模块级 `var` 中组合使用了集合字面量、泛型函数、匿名函数、`sqrt(2.0)` 和 `rng(7)`：

```fx
// init_expr.fox（主程序）
module demo.init_expr : sim
use std.list.*
use std.math.sqrt
use std.random.{Rng, rng}

const base: i32 = 3
const weights: [i32] = [base, base + 1, base + 2]

fn pick_first<T>(xs: ref [T], fallback: T) -> T {
    xs.first() ?? fallback
}

struct Config {
    id: i32
    head: i32 = pick_first(&weights, 0)
    diag: fix = sqrt(2.0)
    seed: Rng = rng(7)
}

var cfg: Config = default
var scaled: [i32] = weights.map(fn(x: i32) { x * 10 })

fn demo() -> (i32, i32, i32) {
    let sum = scaled.fold(0, fn(acc: i32, x: i32) { acc + x })
    let fresh = Config { id: 1 }
    (cfg.head, fresh.head, sum)
}
```

下列扩展把常量 `base` 乘以 2。

```fx
// double_base.fox（扩展）
module double_base : sim
use demo.init_expr.base

patch bigger on base {
    scale 2
}
```

直接运行 `fauxc run init_expr.fox --call demo.init_expr.demo --frames 0`，`base` 为 `3`、`weights` 为 `[3, 4, 5]`、`scaled` 为 `[30, 40, 50]`，返回 `[3,3,120]`。加上 `--mod double_base.fox` 后，`base` 在装载期变为 `6`，依赖它的 `weights`、`scaled`、`cfg.head` 以及函数里新构造的 `fresh.head` 一并更新，返回 `[6,6,210]`。

下一节为[类型下标与声明形式](type-index-and-forms.md)。
