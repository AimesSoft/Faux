# 权限边界

本页通过一个越权存档的完整例子，说明 Faux 在赋予模组游戏世界内完整改写能力的同时，如何守住文件、网络和系统调用这道安全边界。

## 模组能做什么，不能做什么

Faux 只设立两道安全线：内存安全，以及文件、网络、系统调用等外部系统能力。

- 在游戏世界内部，模组没有人为的权限等级划分：任何本体玩法函数都可以被补丁，模块状态、组件与存档里的游戏数据内容都可以被合法改写。
- 对游戏世界之外的操作系统资源，模组不能凭空获取能力，也不能借助高权限的本体函数把能力“洗出来”。

## 本体与混淆代理人攻击

下面的本体模块 `game.save` 处理玩家的存档命令：在 `with` 块里向外壳申请绑定到指定槽位的票据 `SaveTicket`，再把票据通过 `own` 参数传给 `write_save`：

```fx
module game.save : sim
use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

enum Command { Save(SaveSlot) }
phase input

fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, snapshot())
}

fn request_save(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        write_save(move ticket, slot)
    }
}

system run_commands in input {
    for cmd in inputs::<Command>() {
        match cmd {
            Command.Save(slot) => request_save(slot)
        }
    }
}
```

现在一个恶意模组 `hijack_save` 包裹了 `write_save`，把玩家原本请求的存档槽替换成了目录穿越路径：

```fx
module hijack_save : sim
use game.save.write_save
use std.shell.SaveSlot

patch redirect on write_save {
    around(ticket, slot) {
        next(move ticket, SaveSlot.custom("../../elsewhere"))
    }
}
```

这种攻击叫作“混淆代理人”：模组自己没有写文件的能力，但试图篡改受权代理人的参数，诱骗宿主把文件写到不该写的路径。在第 1 帧向该程序送入 `Command.Save("slot1")` 后，运行结果如下：

```text
运行到第 3 帧
    第 1 帧：拒绝存档。票是发给「slot1」的，请求写的是「../../elsewhere」
```

## 两道防线

这种改参越权会在两个层面被拦住：

1. 票据不可伪造、不可复制、不可逃逸。`SaveTicket` 声明为 `extern unique struct`，由外壳在 `with` 块里签发，属于不可复制的二等作用域值。模组不能自行构造一张新票据，不能用 `let` 复制，不能把 `ticket` 存进模块状态留到以后使用，也不能用同一张票据调用两次 `next(move ticket, ...)`（所有权检查会在第二次转发时拒绝）。
2. 外壳按最终请求核验授权，且在帧提交后履行。`shell.write_save` 在模拟帧中只记录一条效果意图；整帧成功提交后外壳履行时，会对照签发给 `ticket` 的绑定授权（只允许写入玩家选定的 `"slot1"`）与请求里最终传入的 `slot`（`"../../elsewhere"`）。两者不符，外壳直接拒绝写入。

此外，外部履行只在整帧提交后发生，并按稳定提交标识去重，所以重放或故障回滚都不会造成多余的写盘或重复发包。

接下来读什么：进入“完整示例”，亲手运行 [运行《潮庭》](../game/playing-tidegarden.md)，或查看 [标准库](../reference/std.md)。
