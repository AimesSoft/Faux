// shell/wgpu 外壳的输入事件（模拟域）。由外壳在每帧步进时送入 inputs(InputEvent)。
module wgpu.input : sim

enum InputEvent {
    /// 键盘按键事件（键名如 "KeyW" / "Space"，true 表示按下、false 表示松开）。
    Key(Text, bool)
    /// 鼠标或右摇杆的相对视角增量。
    PointerDelta(fix, fix)
    /// 鼠标按键（0=左键, 1=中键, 2=右键，true 表示按下）。
    MouseButton(i32, bool)
    /// 滚轮步进（正负表示方向）。
    Wheel(i32)
    /// 帧时间步长（秒，定点数）。
    Tick(fix)
    /// 逻辑视口尺寸变化（宽度、高度，单位逻辑像素）。
    Resize(i32, i32)
}
