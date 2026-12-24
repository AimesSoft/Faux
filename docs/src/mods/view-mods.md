# 表现域模组

本页说明如何编写只影响画面、叠加层或界面的 `: view` 模组，以及它与模拟域之间的单向隔离规则。

## 本体：模拟状态与表现接口

假设本体在模拟域模块 `game.state` 中维护了分数状态，并在表现域模块 `game.hud` 中声明了绘制阶段与外部渲染函数：

```fx
// 本体模拟域
module game.state : sim

struct ScoreState { points: i32 }
var score: ScoreState = default
```

```fx
// 本体表现域接口
module game.hud : view
use std.game.*

phase overlay

extern struct Color
extern fn Color.rgb(r: f32, g: f32, b: f32) -> Color
extern fn hud_bar(label: Text, ratio: f32, color: Color)
extern fn hud_text(panel: Text, line: Text)
```

## 编写表现域模组

只做界面面板、进度条或视觉叠加层的模组，把模块域声明为 `: view`，引入 `std.game`、本体的模拟状态模块和表现接口模块，然后在表现域的阶段（这里是 `overlay`）里声明每帧运行的 `system`：

```fx
module score_hud : view
use std.game.*
use game.state.score
use game.hud.*

system show_score in overlay {
    let ratio = clamp(f32(score.points) / 100.0, 0.0, 1.0)
    hud_bar("进度", ratio, Color.rgb(0.2, 0.8, 0.5))
    hud_text("状态", "分数 " + format(score.points))
}
```

表现域读取模块状态时与 `sim` 域写法一致，但含义不同：这里读到的是上一帧已提交模拟帧的只读快照。

## 表现域的权限与自由度

- 可以使用宽松浮点计算与平台绘制接口：上面的 `show_score` 中直接写 `f32` 与 `0.2`（`: view` 域里无依据小数字面量默认为 `f32`），不需要满足跨平台逐位一致。
- 不能修改模拟状态：在 `: view` 模块中，不能改写模块状态字段，不能生成或销毁实体、增删组件、发出事件、启动任务或安排动作，也不能给 `sim` 函数打补丁。如果界面操作需要触发玩法动作，须通过外壳提交为后续帧的有序 `Command` 输入。
- 表现域模组可以给表现域自身的函数或系统打补丁，写法与模拟域相同。

## 表现域出错不影响模拟

如果 `show_score` 在某一帧因为越界或除零触发了运行时故障，只有出错的这个表现系统被终止，它当帧尚未发布的绘制与面板输出被丢弃并报告外壳。模拟状态不受影响，不会回滚已提交帧，也不会让联机玩家失步。

关于本体如何组织 `sim` 与 `view` 的协作，见 [模拟域与表现域](../game/sim-and-view.md)。

接下来读什么：[故障与卸载迁移](failure-and-uninstall.md)。
