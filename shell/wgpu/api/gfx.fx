// shell/wgpu 外壳的绘制接口（表现域）。
// 仅含声明，由这个外壳基于 Metal / Vulkan / DX12 / WebGPU 履行。
module wgpu.gfx : view

/// 场景主体绘制阶段（3D/2D 世界）。
phase render
/// 界面与准星绘制阶段，在场景主体之后执行。
phase hud after render

extern struct Color
extern fn Color.rgb(r: f32, g: f32, b: f32) -> Color
extern fn Color.rgba(r: f32, g: f32, b: f32, a: f32) -> Color
extern fn Color.mix(a: Color, b: Color, ratio: f32) -> Color

/// 清空背景并设置天空色。
extern fn clear(color: Color)

/// 设置 3D 透视相机（弧度制 yaw / pitch，角度制 fov）。
extern fn camera(eye_x: f32, eye_y: f32, eye_z: f32, yaw: f32, pitch: f32, fov: f32 = 70.0)

/// 设置主方向光方向与强度，以及环境光强度。
extern fn light(dx: f32, dy: f32, dz: f32, intensity: f32 = 1.0, ambient: f32 = 0.45)

/// 按整数槽位加载贴图（PNG，采用 Nearest 像素采样）。
/// path 是资源根目录下的相对路径；绝对路径、含 `..` 的或落在资源根目录之外的路径（包括经符号链接）一律被外壳拒绝。
extern fn load_texture(slot: i32, path: Text)

/// 绘制一个 3D 立方体/长方体（中心位于 (x, y, z)，尺寸 (sx, sy, sz)）。
/// tex_* 为 -1 时使用纯色；否则使用对应槽位的贴图乘以 color。
/// face_mask 按位控制 6 个面的绘制（bit 0=+Y, 1=-Y, 2=+Z, 3=-Z, 4=+X, 5=-X；默认 63 全绘制）。
extern fn draw_box(
    x: f32,
    y: f32,
    z: f32,
    sx: f32,
    sy: f32,
    sz: f32,
    color: Color,
    tex_top: i32 = -1,
    tex_side: i32 = -1,
    tex_bottom: i32 = -1,
    face_mask: i32 = 63,
)

/// 控制原生窗口是否锁定鼠标光标（例如 FPS 游玩时为 true，打开物品栏/菜单时为 false 释放光标）。
extern fn set_cursor_locked(locked: bool)

/// 绘制屏幕像素坐标的 2D 矩形或精灵（原点在左上角）。
extern fn draw_rect_2d(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Color,
    tex: i32 = -1,
    u0: f32 = 0.0,
    v0: f32 = 0.0,
    u1: f32 = 1.0,
    v1: f32 = 1.0,
)

/// 注册或启用全屏后处理 WGSL 着色器（由外壳经 naga 合法编译为原生 GPU 指令，零 CPU JIT）。
/// 传入空字符串可关闭后处理。
extern fn set_post_shader(name: Text, wgsl: Text)
