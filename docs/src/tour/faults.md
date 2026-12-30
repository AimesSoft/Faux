# 故障与可选值

查表时，`m[k]?` 在键不存在时返回 `none`，直接读取 `m[k]` 则触发运行时故障。

## 两类不同的失败

若程序允许缺少记录，用 `T?` 表达该情况。下面的转账函数在扣款前检查两个账户与可用余额。

```fx
module demo.faults : sim

struct Account { balance: i32 }
var accounts: Map<Text, Account> = Map()

// 账户可能尚未创建或余额不足，缺失时直接返回
fn transfer(from: Text, to: Text, amount: i32) -> bool {
    guard amount > 0, from != to else { return false }
    guard alias src = accounts[from]?, src.balance >= amount else { return false }
    guard alias dst = accounts[to]? else { return false }
    src.balance -= amount
    dst.balance += amount
    true
}
```

以下操作会触发运行时故障（`trap`）。

- 普通整数算术溢出或整数除零
- 强制访问已经失效的逻辑位置（见 [位置与别名](places.md)）
- 同一次调用显式传入两个重叠的可写 `inout` 实参
- 对缺失值（`none`）使用 `!` 强制解包
- 数组下标越界或直接读取 `Map` 中不存在的键
- 调用声明了返回值、但运行时和外壳都未提供实现的外部函数
- 确定性燃料耗尽

浮点除零按 IEEE 规则产生无穷大或 NaN。

## 保留错误负载

调用者需要知道拒绝原因时，可以用带负载的枚举。枚举有一个带单项负载的 `Ok(T)` 和至少一个其他变体时，`value?` 在成功时得到 `T`，其他情况从当前函数、匿名函数或返回值子句提前返回完整的原始枚举值。返回类型必须是同一枚举。

```fx
module demo.outcome : sim
enum Outcome { Ok(i32), Refused(i32), Retry(Text) }

fn check(n: i32) -> Outcome {
    if n < 0 { return Outcome.Refused(n) }
    if n > 100 { return Outcome.Retry("limit") }
    Outcome.Ok(n)
}

fn double(n: i32) -> Outcome {
    let accepted = check(n)?
    Outcome.Ok(accepted * 2)
}
```

`double(-3)` 返回 `Outcome.Refused(-3)`。`check(n)` 只求值一次。提前返回会执行已经登记的 `defer`，正常完成的工作会提交此前的写入。下标和注册表条目后的 `?` 仍然只探测是否存在。

## 故障与回滚

Faux 没有 `try / catch`。在 `sim` 域中，故障会中止当前执行步。运行时回滚本步的状态写入、位置见证历史、新投递的任务、事件和待提交请求。已经登记的 `defer` 不会执行。

例如，若转账时目标账户的余额加法溢出，本步对来源账户的扣款也会回滚。宿主可以读取故障记录，决定是否重试。回滚不撤销外部系统已经完成的操作。

在 `view` 域中，运行时终止出错的单元，丢弃它尚未发布的输出。此前已提交的 `sim` 状态保持不变。

数据阶段或补丁组合期间发生错误，装载失败，当前会话保持不变。

下一节为[用标准库写小程序](using-std.md)。
