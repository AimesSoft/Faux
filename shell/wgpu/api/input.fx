// shell/wgpu 外壳的输入事件（模拟域）。由外壳在每帧步进时送入 inputs(InputEvent)。
module wgpu.input : sim

enum InputEvent {
    /// 键盘按键事件（键名如 "KeyW" / "Space"，true 表示按下、false 表示松开）。
    Key(Text, bool)
    /// 鼠标或右摇杆的相对视角增量。
    PointerDelta(fix, fix)
    /// 光标在窗口内的逻辑像素坐标（左上角原点，与 wgpu.gfx.draw_rect_2d 坐标系一致）。
    PointerPos(fix, fix)
    /// 鼠标按键（0=左键, 1=中键, 2=右键，true 表示按下）。
    MouseButton(i32, bool)
    /// 滚轮步进（正负表示方向）。
    Wheel(i32)
    /// 键盘文本输入与 IME 提交文本（已过滤控制字符）。
    Text(Text)
    /// 触摸事件（id、阶段 0=开始 / 1=移动 / 2=结束 / 3=取消、逻辑像素坐标 (x, y)）。
    Touch(i32, i32, fix, fix)
    /// 帧时间步长（秒，定点数）。
    Tick(fix)
    /// 逻辑视口尺寸变化（宽度、高度，单位逻辑像素）。
    Resize(i32, i32)
}

// 回执单独分发，在键鼠输入前处理。已有程序可继续穷尽匹配 InputEvent。
enum ServiceEvent {
    /// 窗口服务的回执（通道、正文、整数参数）。
    Service(Text, Text, i32)
}
