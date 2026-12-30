// shell/wgpu 外壳的绘制接口（表现域）。
// 仅含声明，由这个外壳基于 Metal / Vulkan / DX12 / WebGPU 履行。
module wgpu.gfx : view
use std.game.phase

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
/// 支持换行，Apple 平台用系统字体图集绘制中文；纯 ASCII 保留等宽像素字体。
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

/// 平滑三角网格。顶点每个四个 i32：
/// ① x + 65536*y（各 0..65535）② z + 65536*材质（材质 0..127）③ (nx+128) + 256*(ny+128) + 65536*(nz+128)，法线分量 -127..127
/// ④ 蓝 + 256*绿 + 65536*红 + 16777216*附加值（0..127）。位置 = (x,y,z)原点 + 坐标 * scale / 256。
/// 材质 64 及以上是半透明。indices 每三个一面，逆时针为正面，双面可见。版本与缓存沿用 mesh_cached、draw_mesh、forget_mesh。
extern fn upload_surface(mesh_id: i32, rev: i32, x: f32, y: f32, z: f32, scale: f32, vertices: [i32], indices: [i32])

/// 同 upload_surface，每个顶点末尾多一个 i32：u + 65536*v（u 0..65535、v 0..32767 都对应 0..1）。texture 是贴图槽位。
extern fn upload_surface_uv(mesh_id: i32, rev: i32, x: f32, y: f32, z: f32, scale: f32, vertices: [i32], indices: [i32], texture: i32)

/// 从资源目录装载一个曲面网格文件；路径规则同 load_texture。装好后 mesh_cached(mesh_id, 0) 为真。文件坏了就报错并忽略。
/// 文件是小端：`FXM1` 四字节；u32 标志（1 带骨骼、2 带贴图坐标）；i32 贴图槽位；f32×3 原点；f32 scale；u32 顶点数；u32 索引数；
/// 随后是顶点（与对应的 upload_* 相同的编码）和 u32 索引。装载后与 upload_* 的网格没有区别。
extern fn load_mesh(mesh_id: i32, path: Text)

/// 把一个已上传的曲面网格摆到某处再画一份。同一网格的多次摆放要合成一次实例绘制。
extern fn draw_surface(mesh_id: i32, x: f32, y: f32, z: f32, yaw: f32, pitch: f32, roll: f32, scale: f32, tint: Color, extra: f32 = 0.0)

/// 成片常驻摆放（草、花、碎石）。每份四个 i32：x、y、z（1/256 单位，可为负）、yaw(0..255) + 256*大小(1/64 单位, 1..255) + 65536*附加值(0..127)。
/// set_id 与网格共用编号空间，用 mesh_cached 查版本，用 draw_mesh(set_id) 画。
extern fn upload_scatter(set_id: i32, rev: i32, mesh_id: i32, places: [i32])

/// 带骨骼的曲面。顶点每个六个 i32：前四个同 upload_surface；⑤ 骨头 a + 256*b + 65536*c + 16777216*d（d 0..127）；⑥ 权重 a + 256*b + 65536*c，d 的权重是 255 减去其余。
extern fn upload_skinned(mesh_id: i32, rev: i32, x: f32, y: f32, z: f32, scale: f32, vertices: [i32], indices: [i32])

/// 同 upload_skinned，每个顶点末尾多一个 i32 的贴图坐标，编码同 upload_surface_uv。
extern fn upload_skinned_uv(mesh_id: i32, rev: i32, x: f32, y: f32, z: f32, scale: f32, vertices: [i32], indices: [i32], texture: i32)

/// pose 每块骨头十二个 f32：行主序的 3×4 矩阵，把绑定姿势下的顶点送到角色自身坐标；最多 128 块。然后整体按 yaw、scale 摆到 (x,y,z)。同一帧可以画很多个角色。
extern fn draw_skinned(mesh_id: i32, x: f32, y: f32, z: f32, yaw: f32, scale: f32, pose: [f32], tint: Color, extra: f32 = 0.0)

/// 之后画的曲面和带骨骼的曲面加描边（反向外壳法），width 是屏幕逻辑像素，随距离适当变细；0 关闭。每帧开始是 0。
/// 实际宽度还要乘顶点附加值（0..127 对应 0..1），发梢一类可以逐渐变细；附加值为 0 的地方不描。细到不足一个物理像素时改为变淡。
/// 画风可以定义 `fn look_outline(s: Surface) -> vec4<f32>` 决定颜色与哪里不描（alpha 0），没定义就用 color。
extern fn outline(width: f32, color: Color)

/// 每帧现给的三角带：刀光、拖尾、法阵。每个顶点九个 f32：x y z r g b a u v；以画风里的材质画（材质 64 及以上半透明，uv 与 a 放进 Surface）。
extern fn draw_strip(points: [f32], material: i32)

/// 每帧现给的朝向相机的光点。每个八个 f32：x y z 大小 r g b 形状与透明度（整数部分是形状 0..31，小数部分是透明度）。材质 127，uv 是 -1..1，上千个也要快。
extern fn draw_sparks(points: [f32])

/// 相机横滚（弧度），绕视线转，做震动用。每帧开始是 0。
extern fn camera_roll(roll: f32)

/// 之后的绘制进哪个世界：1 只在真实世界，2 只在倒影里，3 两边都有（每帧开始是 3）。
extern fn layer(mask: i32)

/// 本帧打开水平镜面。倒影以半分辨率单独画一遍，供着色器取用。
extern fn mirror(y: f32)

/// 换上程序自己的画风。wgsl 为空恢复内置画风。编译不过就报错并退回内置画风，不能崩。
/// 设一次就一直有效，每帧重复给同一份不会重新编译。
extern fn set_look(name: Text, wgsl: Text)

/// 画风着色器可读的十六组参数。
extern fn look_param(slot: i32, x: f32, y: f32, z: f32 = 0.0, w: f32 = 0.0)

/// 同 load_texture，但线性采样并带多级缩小图，适合曲面贴图。
extern fn load_texture_smooth(slot: i32, path: Text)

/// 平滑的 2D 图元：圆角矩形（radius 取半边长就是圆），soft 是边缘羽化的逻辑像素数，大值可作光晕。
extern fn draw_round_2d(x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color, soft: f32 = 1.0)

/// 用系统字体画清晰文字（中英文都行，抗锯齿，按物理分辨率栅格化）。font 0 无衬线、1 衬线（苹果上用宋体一类）；align 0 左 1 中 2 右；size 是逻辑像素字号。没有系统字体的平台退回内置位图。
extern fn draw_label_2d(x: f32, y: f32, text: Text, size: f32, color: Color, font: i32 = 0, align: i32 = 0)

/// 在世界某点的投影处画居中的清晰文字，不受遮挡；按这一帧最后一次 camera 计算，在相机后面就不画。
extern fn draw_label_3d(x: f32, y: f32, z: f32, text: Text, size: f32, color: Color, font: i32 = 0)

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
