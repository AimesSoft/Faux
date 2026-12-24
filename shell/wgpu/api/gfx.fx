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

/// 启用天空、雾和动态水面；light 的方向指向太阳，负仰角进入夜间。质量 0 省电、1 均衡、2 精细。
extern fn atmosphere(seconds: f32, fog_distance: f32 = 180.0, quality: i32 = 1, exposure: f32 = 1.0, bloom: f32 = 0.3)

/// 最多四盏局部灯。发光表面用亮度大于 1 的盒体颜色或分块材质 2。
extern fn point_light(x: f32, y: f32, z: f32, radius: f32, color: Color)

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

/// 绘制一个按欧拉角 (rx, ry, rz)（弧度，绕局部 X → Y → Z 顺序，即 Rz * Ry * Rx）旋转后的 3D 长方体。
/// 贴图、透明排序与 6 面剔除语义与 draw_box 完全一致。
extern fn draw_box_rotated(
    x: f32,
    y: f32,
    z: f32,
    sx: f32,
    sy: f32,
    sz: f32,
    rx: f32,
    ry: f32,
    rz: f32,
    color: Color,
    tex_top: i32 = -1,
    tex_side: i32 = -1,
    tex_bottom: i32 = -1,
    face_mask: i32 = 63,
)

/// 绘制中心位于 (x, y, z)、尺寸 (sx, sy, sz) 的 3D 轴对齐线框盒（12 条边），适用于选框、碰撞箱与调试边界。
extern fn draw_box_wireframe(
    x: f32,
    y: f32,
    z: f32,
    sx: f32,
    sy: f32,
    sz: f32,
    color: Color,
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

/// 使用外壳内置 8×8 等宽像素字体在逻辑像素 (x, y) 起绘制 2D 文本。
/// 支持 `\n` 换行（单字宽 8 * scale、行距 10 * scale）；可见 ASCII 0x20..=0x7E 渲染清晰字形，其他字符绘制安全方框占位符。
extern fn draw_text_2d(
    x: f32,
    y: f32,
    text: Text,
    color: Color,
    scale: f32 = 2.0,
)

/// 注册或启用全屏后处理 WGSL 着色器（由外壳经 naga 合法编译为原生 GPU 指令，零 CPU JIT）。
/// 传入空字符串可关闭后处理。
extern fn set_post_shader(name: Text, wgsl: Text)

/// 查询外壳是否已为该槽位缓存过贴图（允许无状态表现域避免每帧重复提交 load_texture）。
extern fn texture_cached(slot: i32) -> bool

/// 查询编号为 mesh_id 的静态 3D 网格是否已按版本号 rev 烘焙并常驻 GPU 显存。
extern fn mesh_cached(mesh_id: i32, rev: i32) -> bool

/// 开始录制/重建编号为 mesh_id、版本号为 rev 的静态 3D 网格。
/// 直到 end_mesh() 前提交的 draw_box / draw_box_rotated 均收入该静态网格（不直接作为临时动态盒提交）。
extern fn begin_mesh(mesh_id: i32, rev: i32)

/// 结束当前静态 3D 网格录制并触发 GPU 常驻顶点缓冲烘焙。
extern fn end_mesh()

/// 绘制已缓存的常驻 GPU 静态 3D 网格 mesh_id（零逐盒循环、零 CPU 顶点重建与 Buffer 重建）。
extern fn draw_mesh(mesh_id: i32)

/// 一次交付一个分块的四边形数组，每面依次三个 i32，面原点为切平面内坐标最小的角。
/// ① 局部 x + 256*z + 65536*y + 16777216*方向（各坐标 0..255，方向顺序同 face_mask）。
/// ② 宽 + 256*高 + 65536*四角遮蔽；宽高 1..255，沿 XZ、XY 或 ZY，遮蔽按 00、10、01、11 各占两位。
/// ③ 蓝 + 256*绿 + 65536*红 + 16777216*材质（0 实色、1 水、2 发光）。
/// 版本查询和绘制复用 mesh_cached 和 draw_mesh。未改变的分块不必再次提交。
extern fn upload_chunk(mesh_id: i32, rev: i32, x: i32, y: i32, z: i32, faces: [i32])

/// 从常驻网格和版本表同时移除。
extern fn forget_mesh(mesh_id: i32)
