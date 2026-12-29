# 结构与枚举

本页介绍 Faux 的记录类型、副本更新写法、带负载的枚举以及 `match` 模式匹配。

## 结构体与副本更新

普通数据用 `struct` 声明，字段之间用逗号或换行隔开，也可以带默认值：

```fx
module demo.structs : sim

struct Item {
    name: Text
    price: i32
}

struct Config {
    width: i32 = 800
    height: i32 = 600
}
```

构造结构体时写出字段名；带默认值的字段可以省略：

```fx
fn make_examples() -> (Item, Config) {
    let paper = Item { name: "纸张", price: 20 }
    let cfg = Config { width: 1024 }
    (paper, cfg)
}
```

如果只需要修改已有结构体里的几个字段并得到新副本，可以用 `with { ... }` 表达式（不改变原值）：

```fx
fn half_price(item: Item) -> Item {
    item with { price: item.price / 2 }
}
```

需要声明不可复制的记录类型时，写作 `unique struct`。它的值不能按值复制、作为函数返回值返回，也不能存入结构体字段、数组、元组或可选值，只能通过 `move` 移交给 `own` 参数，或者用 `&` 按位置借给 `ref` / `inout` 参数（宿主的写入票据 `SaveTicket` 就是这种类型，见 [函数与传递方式](functions.md)）：

```fx
unique struct Ticket { job_id: i32 }

fn consume_ticket(ticket: own Ticket) -> i32 {
    ticket.job_id
}

fn use_ticket() -> i32 {
    let k = Ticket { job_id: 7 }
    consume_ticket(move k)
}
```

## 枚举与带负载变体

枚举用 `enum` 声明，每个变体可以不带数据，也可以带一个或多个负载类型：

```fx
enum FileState { Closed, Locked(i32), Open }
```

无论在表达式里构造，还是在 `match` 模式里匹配，枚举变体都必须带着枚举的名字写，即写作 `FileState.Closed`、`FileState.Locked(code)`，不能省去 `FileState.`：

```fx
fn describe(state: FileState) -> Text {
    match state {
        FileState.Closed => "已关闭"
        FileState.Locked(code) => "锁定进程 #" + format(code)
        FileState.Open => "已打开"
    }
}
```

这条规则避免了一类常见的静默错误：在 `match` 模式里，不带点的单个标识符永远表示变量绑定（匹配一切）。强制写出枚举名后，拼错变体名会直接报错，不会被误当成吞掉剩余分支的通配绑定。

## `match` 模式匹配

`match` 是表达式，每个分支写作 `模式 => 表达式`（多条语句时用 `{ ... }` 块）。常见模式包括：

- 枚举变体模式：`FileState.Locked(code)`
- 元组模式：`(a, b)`
- 字面量模式：`0`、`true`、`none`
- 绑定与通配：单个名字（捕获值）或 `_`（忽略该项）

`match` 必须覆盖被匹配类型的所有情况。编译器按模式的结构逐层计算覆盖面，涵盖枚举的各个变体及其负载、`bool` 的 `true` / `false`、可选值的 `none` 与有值情况以及元组的各个分量。缺少情况时会报覆盖不全；如果某一条分支相对于前面已有分支已经不再覆盖任何新情况（例如通配分支之后的分支或重复的模式），编译器会直接报错。

`extend` 可以给已有的结构体加字段、给已有的枚举加变体。详见 [扩展结构与枚举](../mods/extending-types.md)。

下一节为[位置与别名](places.md)。
