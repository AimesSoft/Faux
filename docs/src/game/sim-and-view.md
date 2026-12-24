# 模拟域与表现域

本页说明 Faux 为什么要把程序划分为模拟域（`sim`）和表现域（`view`），以及两者如何通过输入指令与只读快照协作。

## 为什么切分两个域

模拟程序同时面对两类相互冲突的需求：核心状态模拟必须跨平台逐位一致（用于锁步联机、重放与整帧回滚），而画面绘制、粒子与界面排版需要利用各平台的宽松浮点与图形特性，且界面出错不应该中断模拟。

Faux 把这种切分放进模块声明里：每个文件开头必须标明 `: sim`、`: view` 或 `: gpu`（见 [模块与域](../tour/modules.md)）。

## 模拟域（`sim`）如何工作

`sim` 域可以读写会话中的模块状态与游戏框架的实体组件：

- 在 `input` 阶段通过 `inputs::<Command>()` 读取本帧由外壳固定的有序外部输入。
- 按确定性串行历史推进所有系统与任务，使用严格浮点、定点数与检查溢出的整数。
- 帧末无故障时一次性提交新状态与无返回值的外部请求。

```fx
module game.sim_ex : sim
use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

struct Position { x: i32 }
impl Component for Position {}
struct ScoreState { points: i32 }
var score: ScoreState = default

enum Command {
    Move(Entity, i32)
    Save(SaveSlot)
}

phase input

fn request_save(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        shell.write_save(move ticket, slot, snapshot())
    }
}

system run_commands in input {
    for cmd in inputs::<Command>() {
        match cmd {
            Command.Move(id, dx) => {
                if alias pos = id[Position]? { pos.x += dx }
            }
            Command.Save(slot) => request_save(slot)
        }
    }
}
```

## 表现域（`view`）如何工作

表现域同样可以引入 `std.game`，用阶段（`phase`）和系统（`system`）组织每帧绘制，在模拟帧提交之后运行。表现域读取模块状态和实体组件时，看到的是上一帧已提交的只读模拟快照；`for e in events::<T>()` 读到的是刚提交那一帧公开的全部事件。表现域不能修改模块状态，也不能生成或销毁实体、增删组件、发出事件（`emit`）、启动任务（`start`）或安排持久动作（`schedule`）。

绘制和输入接口不属于标准库，而是由外壳或本体在 `: view` 模块里用外部声明开放给模组（有返回值的外部函数由外壳在创建会话时登记，无返回值的记为绘制请求交给外壳）：

```fx
module game.hud : view
use std.game.*

phase overlay

extern struct Color
extern fn Color.rgb(r: f32, g: f32, b: f32) -> Color
extern fn hud_bar(label: Text, ratio: f32, color: Color)
extern fn hud_text(panel: Text, line: Text)
```

表现域模组随后在 `overlay` 阶段声明系统，读取状态快照与事件并调用这些接口绘制叠加层或面板（完整例子见 [表现域模组](../mods/view-mods.md)）。如果用户在界面上触发操作，表现层不能直接改写模拟状态，而是把意图提交给外壳，转为后续模拟帧的有序 `Command` 输入。

## 表现域的对象管理与故障隔离

表现域同样不引入引用类（`class`），而是以对象池、句柄与作用域所有者管理表现对象；弱关系在显式移除或所有者作用域退出时按逆序失效，不随底层引用计数的释放时机飘移。

在故障隔离上，表现域系统或任务触发故障时，只终止该表现单元、丢弃其当帧未发布的绘制与界面输出并报告外壳，不回滚也不中断模拟。

## GPU 域的边界

`: gpu` 模块用于在加载期转译为平台着色器，其中不能访问会话状态，未标注类型的小数字面量必须显式写出类型。用于表现渲染时不受逐位确定性约束；用于参与模拟计算时，必须等价于确定性批量操作（涵盖数值、写冲突顺序、归约顺序和故障）。

接下来读什么：[外部声明与外壳](extern-and-shell.md)。
