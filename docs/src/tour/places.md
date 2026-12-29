# 位置与别名

位置指定要读写的变量、字段或容器元素。

## 用 `alias` 绑定位置

`let` 绑定一个值。`alias` 给已有的位置起名。通过别名读写会直接读写原变量或容器元素。

```fx
module demo.places : sim

struct Account { balance: i32, fee: i32 }
var accounts: Map<Text, Account> = Map()

// 错误示范：想扣款却写了 let（拿到的是副本）
fn charge_wrong(owner: Text, amount: i32) {
    guard let acc = accounts[owner]? else { return }
    // acc 只是拷贝，即使改成 var，修改它的 balance 也不会影响 accounts 里的记录
    let _ = acc.balance - amount
}

// 正确写法：用 alias 拿到表项的位置
fn charge(owner: Text, amount: i32) {
    guard alias acc = accounts[owner]? else { return }
    let total = amount + acc.fee
    acc.balance = max(0, acc.balance - total)
    if acc.balance == 0 {
        accounts.remove(owner)
    }
}
```

同样，对模块状态的槽位赋值时，`alias` 也是直接写回原槽：

```fx
struct Counter { value: i32 }
var counter: Counter = default

fn next_id() -> i32 {
    alias value = counter.value
    value += 1
    value
}
```

在 `if` 和 `guard` 条件里，同样用 `alias` 绑定可能缺失的位置：

```fx
fn refund_if_present(owner: Text, bonus: i32) {
    if alias acc = accounts[owner]? {
        acc.balance += bonus
    }
}
```

给下标或注册表条目加上 `?` 会得到可选值（`T?`）。要拿到可能不存在的位置，使用条件语句 `if alias x = e?` 或 `guard alias x = e? else { ... }`。不带条件的普通 `alias` 右边不能以 `?` 结尾。表达式前加上 `#名` 标记不改变这些规则。结果枚举后的 `?` 另见[保留错误负载](faults.md#保留错误负载)。

## `&` 的用途

`&` 只能直接写在函数调用的实参前面，把位置交给接收 `inout T` 或 `ref T` 参数的被调者，例如 `add_item(&stock, "纸张", 1)`。如果 `&` 后面已经是 `alias` 绑定的名字或 `inout` / `ref` 参数，这是一次裸转发，不触发有效性检查。不能用 `&` 给局部变量起别名，也不能让它单独出现在其他表达式中。

## 重入与重叠检查

持有 `alias` 期间，其他函数仍可访问同一模块状态。假设 `charge` 绑定 `acc` 后调用 `fee_of(owner)` 计算手续费。若后者的补丁修改了 `accounts[owner].balance`，随后读取 `acc.balance` 就会得到新值。若补丁删除了该表项，随后读写 `acc.balance` 会触发位置失效故障。

只有同一次函数调用中显式传入两个重叠的可写 `inout` 实参时才会触发重叠检查：若两者指向同一个变量、字段或存在包含关系，编译期直接拒绝；涉及数组或表下标时留到运行期进入被调者前检查（如果补丁用 `next(...)` 换了实参，进入下游前会再检查一次），重叠时触发实参重叠故障。

## 位置何时有效，何时失效

位置语义上记录的是“从哪里出发、沿什么路径走”以及路径上每一步的存在见证。下标在形成位置时求值一次；取字段和下标时，父位置必须存在；真正读写时沿整条路径再找一遍并核对每一步的见证。唯一的原则是：路径上每一步捕获的存在必须自形成以来连续延续；只要某一步断过一次（例如表项删掉再插回获得新的安装序号），即使后面值变回一模一样，旧位置也不会复活。

给 `Map` 的下标赋值时，如果键尚不存在会自动插入；其余所有写入（包括数组下标赋值）都要求目标位置已经存在。

| 场景 | 对已有位置的影响 |
| :--- | :--- |
| 结构体或元组整体赋新值 | 固定字段位置延续，指向新值的同名字段 |
| 枚举整体赋新值 | 写入前后为同一个变体 tag 时负载位置延续；换到别的 tag 再换回原 tag，旧负载位置永久失效 |
| 数组改写单个元素、扩容、尾部 `push` | 原有前缀元素的位置延续有效 |
| 数组在下标 `k` 插入或删除 | 下标 `< k` 的位置延续；下标 `≥ k` 的位置失效 |
| 数组整体赋值（哪怕赋回等值副本）、排序、清空 | 全部旧元素位置失效 |
| Map 改写已有键的值、内部重排 | 键项位置延续 |
| Map 删键再插同键、整体替换 Map | 旧键项位置失效 |

用 `TypeIndex` 定义的类型下标沿用底层容器的位置规则。参见[类型下标与声明形式](type-index-and-forms.md)。

几条需要注意的边界行为：

- 延迟检查：把一个已经失效的位置原样转发给一个不访问它的函数不会报错；只要新形成子投影、读（哪怕读出的值未使用）或写，就会立刻触发故障。
- 容器本身失效：带 `?` 的下标和 `has` 只放过“这个键或下标不存在”这一种情形。如果被查的容器自己已经不在了（例如别名 `b` 指着某个数组元素里的映射，而那个元素已被删掉），`b.has(k)`、`b[k]?`、`if alias v = b[k]?` 都是运行时故障 `InvalidLocation`，和 `b.len()` 一样，不会当成“没有”。
- 复合赋值顺序：对 `a[i] += rhs()`，先形成左边的位置并读出旧值，再求 `rhs()`，最后重验该位置并写入“旧值 + 右值”。若 `a[i]` 原来是 `10`，`rhs()` 期间某补丁把 `a[i]` 改成了 `40` 并返回 `2`，最终写入 `12`；若 `rhs()` 删除了该元素，最终写入时触发位置失效故障。
- 不可逃逸：位置是有作用域的二等值，不能存入结构体、数组或模块状态，不能作为函数返回值，也不能被逃逸闭包捕获。

下一节为[集合](collections.md)。
