# 外部声明与外壳

本页介绍 Faux 代码如何用 `extern` 对接外壳（宿主运行时与引擎原生层），以及文件存档这类特权操作为何必须经过 `with` 和权限票据。

## 外部声明：`extern struct` 与 `extern fn`

由外壳、平台运行时或引擎渲染层提供实现的类型和函数，在 `.fx` 文件里用 `extern struct` 和 `extern fn` 写出签名，不写结构体字段或函数体。例如外壳提供的存档接口（属于 `std.shell` 模块）：

```fx
module std.shell : sim

extern struct SaveSlot
/// 针对某一个存档槽发的票。只能在 `with` 块里持有并往下传。
extern unique struct SaveTicket
extern struct WorldSnapshot

extern fn SaveSlot.custom(path: Text) -> SaveSlot
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
/// 发出存档请求。请求在帧提交之后由外壳履行；槽与票对不上则不履行。
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
```

外部声明划清了语言内部代码与外部系统能力的边界：凡是外壳没有在这里声明的系统能力，本体和模组都拿不到。

## 票据与 `with` 块

Faux 不在函数签名上另写权限标注，也没有“当前环境有什么权限”的隐式状态。需要发起特权请求的函数，直接把票据声明为 `own` 参数；没有票据就调用不了：

```fx
module game.save_ex : sim
use std.shell
use std.shell.{SaveSlot, SaveTicket}

/// 存档要用外壳发的票。票只能往下传，不能留着。
fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, world.snapshot())
}

fn request_save(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        write_save(move ticket, slot)
    }
}
```

票据声明为 `unique struct`，属于不可复制、不可逃逸的二等值：不能用 `let u = ticket` 复制，不能作为返回值带出函数，也不能存入结构体、组件或闭包，因此必须用 `with ticket = ... { ... }` 在块内持有，并用 `move ticket` 向下移交给 `own` 参数。移交之后，当前块不能再次使用同一张票据。

## 意图提交与外壳履行

在模拟帧中调用 `shell.write_save(...)` 并不会立刻写磁盘——否则同一帧后面出错回滚时，已经写到硬盘的文件无法撤销。整个履行流程分四步：

1. 模拟帧内调用特权外部函数时，只记录一条待履行的效果意图，并绑定票据和最终参数。
2. 若本帧发生故障回滚，这些意图全部作废，不触碰外部世界。
3. 整帧成功提交后，外壳按顺序逐条核验并履行意图：仅当票据有效、未超允许次数，且票据绑定的授权范围与最终请求参数相符（例如票据签发的存档槽与请求中的 `slot` 一致）时，才执行实际写入。
4. 外壳按稳定提交标识去重，避免重放同一帧时重复写盘或重复发包；若磁盘已满或网络中断导致履行失败，不倒改已提交的模拟帧，而是把结果作为后续帧的有序输入反馈给游戏。

这种机制也阻止了模组借高权函数改参越权；具体例子见 [权限边界](../mods/permissions.md)。

接下来读什么：[一帧怎样运行](running.md)。
