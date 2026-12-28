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

/// 设置 3D 正交相机。yaw、pitch 为弧度，height 为可见区域的世界纵向跨度，宽度依视口宽高比计算。
extern fn camera_orthographic(eye_x: f32, eye_y: f32, eye_z: f32, yaw: f32, pitch: f32, height: f32)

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

/// 以 256×256 格排布的 Unicode BMP 等宽点阵图集。ASCII 占半格，超长文本自动换行。
/// align 0 居左、1 居中、2 居右、3 末行溢出时从末尾显示；height 是一个全角字的高度。
extern fn bitmap_text(x: f32, y: f32, text: Text, color: Color, tex: i32, height: f32,
                      width: f32, lines: i32 = 1, align: i32 = 0)

/// 3D 与 HUD 之间的环境合成。读取资源目录的 WGSL，沿 y=plane 生成真实镜像缓冲。
/// group(0) 依次是场景、镜像、最近邻采样器、uniform 三个 vec4（宽高、逻辑宽高、a…h）。
extern fn environment(path: Text, plane: f32, a: f32, b: f32, c: f32, d: f32,
                      e: f32 = 0.0, f: f32 = 0.0, g: f32 = 0.0, h: f32 = 0.0)

/// 环境合成的可选图集，取自 load_texture 已加载的槽位。group(1) 绑定 0 为 texture_2d<f32>，绑定 1 为最近邻 sampler。
/// 未提交或槽位缺失时使用纯白色 1×1 贴图。切换图集不重建环境着色器。
extern fn environment_texture(slot: i32)

/// 使用环境合成时启用正交阴影贴图。中心为世界坐标，yaw、pitch 是光线朝向的弧度，span 为视锥宽度。
/// 环境着色器绑定 4/5 是场景深度与光空间深度。3 中原 48 字节后依次追加
/// 逆视图投影矩阵、光源视图投影矩阵、vec4(阴影贴图尺寸, 跨度, 水平面高度, 保留)。
extern fn directional_shadow(x: f32, y: f32, z: f32, yaw: f32, pitch: f32, span: f32)

/// 环境着色器 binding 3 的前 192 字节之后为 array<vec4f,256>。每帧重置，仅接收索引 0 至 255。
extern fn environment_data(index: i32, x: f32, y: f32, z: f32, w: f32)

/// 发送给原生窗口的请求。未启用的服务不执行。回执经 ServiceEvent.Service 输入。
extern fn signal(channel: Text, payload: Text = "", code: i32 = 0)

/// 从 48×48×32 个体素批量录制 36 块 8×8 的静态网格。revs 负数跳过该块。
/// layers 和 weights 分别以 6 位与 4 位小端定宽打包。若 patterns 长度为 140，
/// layers 位 48..55 分别为八层的高位。patterns 末尾 128 项为自定义方块的顶面、侧面贴图对。
/// patterns 为四组（材料、顶面贴图序号、步长），drops 按两种流体各 16 个流量级别排列。
extern fn voxel_batch(first:i32, cap:i32, sea:i32, slab:fix, water:i32, lava:i32,
    top:i32, side:i32, layers:[i64;9216], weights:[i64;6912], depth:[i32;2304],
    revs:[i32], patterns:[i32], drops:[fix])
