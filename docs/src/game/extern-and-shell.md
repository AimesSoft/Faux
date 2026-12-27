# 外部声明与外壳

本页介绍 Faux 代码如何用 `extern` 对接外壳（宿主运行时与平台层）、有返回值与无返回值外部函数的分发规则、标准库与外壳接口的边界，以及文件存档这类特权操作为何必须经过 `with` 和权限票据。

## 外部声明：`extern struct` 与 `extern fn`

由外壳、平台运行时或渲染层提供实现的类型和函数，在 `.fx` 文件里用 `extern struct` 和 `extern fn` 写出签名，不写结构体字段或函数体。例如外壳提供的存档接口（属于 `std.shell` 模块）：

```fx
module std.shell : sim

extern struct SaveSlot
/// 针对某一个存档槽发的票。只能在 `with` 块里持有并往下传。
extern unique struct SaveTicket
extern struct WorldSnapshot

extern fn SaveSlot.custom(path: Text) -> SaveSlot
/// 捕获可持久化的状态。模块级 transient var 不写入存档。
extern fn snapshot() -> WorldSnapshot
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
/// 发出存档请求。请求在帧提交之后由外壳履行；槽与票对不上则不履行。
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
```

外部声明划清了语言内部代码与外部系统能力的边界：凡是外壳没有在这里声明的系统能力，本体和模组都拿不到。

## 标准库与外壳接口的划分

标准库（`std/`）除声明运行时与框架边界的 `std.core`、`std.game`、`std.shell` 外，还包含一批用 Faux 写的常用模块（其中 `std.bits` 和 `std.text` 各声明了少量由运行时提供的底层原语），详见 [标准库](../reference/std.md)。`fauxc` 等工具会按 `use` 自动补齐用到的标准库模块，命令行不必手列。

绘制与输入接口不在标准库里，而是由各自外壳按自己的平台能力声明并提供。例如基于 `wgpu` 的跨平台原生 GPU 外壳把接口放在 `shell/wgpu/api/` 下，分别声明为 `wgpu.gfx`（表现域绘制与后处理着色器）与 `wgpu.input`（模拟域输入事件）。换用其他外壳（如浏览器或 Apple 原生外壳）时，使用对应外壳声明的渲染与输入模块。

外壳对其自身接口施加的平台安全限制也在外壳层执行。例如 `wgpu` 外壳的 `wgpu.gfx.load_texture(slot, path)` 只接受资源根目录（`--asset-root`）下的相对路径，绝对路径、包含 `..` 的路径，以及经符号链接指向资源根目录之外的路径一律拒绝。

## 外部函数的三类处理方式

调用一个不是内建原语的 `extern fn` 时，运行器按签名和外壳登记情况分三种方式处理：

1. **有返回值且外壳已登记实现**：外壳在创建会话时登记有返回值的外部函数（例如 `wgpu.gfx.Color.rgb`、`Color.mix`）。调用时立即执行外壳实现并返回结果。
2. **没有返回值、又没有外壳实现**：调用不立刻触发外部副作用，而是记录为一条请求（带函数名与求值后的实参）。模拟域中记下的请求（如 `std.shell.write_save`、`std.core.print`）在整帧提交后交给外壳处理；表现域中记下的请求（如绘制调用）在该表现系统无故障结束后交给外壳。
3. **有返回值却没有实现**：运行时和外壳都没有提供对应实现时，调用该外部函数会直接触发运行时故障（“运行时没有提供”）。

下面的独立示例展示了无返回值外部函数与缺少实现的有返回值外部函数：

```fx
module demo.extern_dispatch : sim
use std.game.*

extern fn emit_metric(name: Text, value: i32)
extern fn missing_host_fn() -> i32

phase logic

system record in logic {
    emit_metric("ticks", 1)
}

fn call_missing() -> i32 {
    missing_host_fn()
}
```

推进 `demo.extern_dispatch` 一帧时，`emit_metric` 没有返回值，调用记成请求不会出错；若用 `--call demo.extern_dispatch.call_missing` 调用 `missing_host_fn()`，则会立即报“运行时没有提供”的故障。

## 票据与 `with` 块

Faux 不在函数签名上另写权限标注，也没有“当前环境有什么权限”的隐式状态。需要发起特权请求的函数，直接把票据声明为 `own` 参数；没有票据就调用不了：

```fx
module game.save_ex : sim
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

/// 存档要用外壳发的票。票只能往下传，不能留着。
fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, snapshot())
}

fn request_save(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        write_save(move ticket, slot)
    }
}
```

票据声明为 `unique struct`，属于不可复制、不可逃逸的二等值：不能用 `let u = ticket` 复制，不能作为返回值带出函数，也不能存入结构体、组件或闭包，因此必须用 `with ticket = ... { ... }` 在块内持有，并用 `move ticket` 向下移交给 `own` 参数。移交之后，当前块不能再次使用同一张票据。

## 请求提交与外壳履行

在模拟帧中调用 `shell.write_save(...)` 或 `print(...)` 并不会立刻写磁盘或打印——否则同一帧后面出错回滚时，已经发生的外部副作用无法撤销。整个履行流程分四步：

1. 模拟帧内调用无返回值外部函数时，只记录一条待履行请求，并绑定票据（如有）和最终实参。
2. 若本帧发生故障回滚，这些请求全部作废，不触碰外部世界。
3. 整帧成功提交后，外壳按顺序逐条核验并履行请求：例如 `std.core.print` 写入已提交输出；对存档请求，仅当票据有效、未超允许次数，且票据绑定的授权范围与最终请求参数相符（签发的存档槽与请求中的 `slot` 一致）时，才执行写入。
4. 外壳按稳定提交标识去重，避免重放同一帧时重复写盘或重复发包；若磁盘已满或网络中断导致履行失败，不倒改已提交的模拟帧，而是把结果作为后续帧的有序输入反馈给程序。

这种机制也阻止了模组借高权函数改参越权；具体例子见 [权限边界](../mods/permissions.md)。

接下来读什么：[一帧怎样运行](running.md)。
