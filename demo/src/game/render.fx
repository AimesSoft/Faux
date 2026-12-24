// 表现层向模组开放的接口。实现在游戏的渲染代码里，这里只有声明。
module tidegarden.render : view
use std.game.*

/// 场景画完之后、界面画出之前。模组的叠加层画在这里。
phase overlay

extern struct Color
extern fn Color.rgb(r: f32, g: f32, b: f32) -> Color
extern fn Color.mix(a: Color, b: Color, ratio: f32) -> Color

/// 在名为 layer 的叠加层上给一格填色。同名的层在一帧里只创建一次。
extern fn fill_cell(layer: Text, index: u32, color: Color)

/// 在名为 panel 的面板上加一行文字。
extern fn panel_text(panel: Text, line: Text)
