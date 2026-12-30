# Faux 原生 GPU 外壳（`shell/wgpu`）

可选的 [桌面工作室](WORKSHOP.md) 支持隔离试做、像素画笔、本地图片导入和按需查阅公开资料。

本目录提供一个不依赖浏览器的跨平台原生宿主外壳 `faux-wgpu`，基于 `wgpu`、`naga` 与 `winit` 构建。它向 Faux 程序提供自己的绘制接口 `wgpu.gfx` 与声音接口 `wgpu.sound`（表现域），以及输入接口 `wgpu.input`（模拟域），声明位于 `api/` 下，不属于 `std/` 标准库。

在 iOS 和 macOS 上发静态链接的原生应用，见 [Apple 打包与触控配置](apple/README.md)。Apple 应用与桌面命令行共用本目录的渲染器。

## NekoBako 与桌面工作室

[NekoBako](https://github.com/AimesSoft/NekoBako) 提供清单、Faux 插件、模拟示例和打包工具。项目代码使用 `std.game` 的组件、变量、阶段和系统。运行 `cargo build --locked --release --features tracks` 可加上桌面循环音轨，`--features player` 另启用 Windows 无控制台的发行入口。Linux 上编译音轨需要 ALSA 开发包。嵌入式宿主可继续使用 `cargo build --lib --no-default-features`。

- `camera_orthographic` 接受以世界单位计的视野高度。`voxel_batch` 将盒体缓存按分块更新。`environment` 为盒体世界指定水面、倒影和材质合成程序，配合 `directional_shadow` 使用。普通网格项目继续使用下文的曲面与画风接口。
- `--desktop` 为窗口提供存读档、截图和游戏信号。信号通过 `wgpu.input.ServiceEvent` 独立分发。`--replay` 支持 JSON 帧表，可与原有的 `--send-input 帧:JSON` 一同使用。
- `--save-additions` 每次传入同一版新增的资源全名并用逗号分开。只有缺少整组连续的末尾版本时才补初始值。旧版同名资源记录按 `resource time` 到 `struct TimeState` 和 `var time: TimeState = default` 的规则读取，仍校验字段和类型。
- `--atelier` 需要项目提供素材清单和对应的岛屿资源。工作室在子进程内试跑玩家的 Faux 原稿，受内存、步数、输出和时间限制。旧稿在编译时局部转换，不修改源文本。在线委托需要宿主另行指定凭据文件和提示文件。外部模组不启用在线委托。密钥不得放入游戏资源或仓库。

## 分块地形与网格

程序在表现域自己构造外露面，用 `mesh_cached(id, rev)` 查询是否已缓存该版本，未命中时再调用一次 `upload_chunk(id, rev, x, y, z, faces)`。下面两个面组成一块顶面和一面侧墙：

```fx
module demo.chunk : view
use wgpu.gfx.*

fn draw_sample_chunk() {
    if not mesh_cached(7, 1) {
        let faces: [i32] = [65536, 4112, 4423501, 33558528, 272, 3495260]
        upload_chunk(7, 1, 0, 0, 0, faces)
    }
    draw_mesh(7)
}
```

分块网格的约定如下：

- **编码与显存布局**：`faces` 每三个 `i32` 描述一个面，字节编码与四角遮蔽顺序见 [gfx.fox](api/gfx.fox)。世界原点加上面偏移须落在有符号 16 位整数范围内。每个面占 16 字节显存，由顶点着色器展开为两个三角形。
- **编号与卸载**：分块与 `begin_mesh` 录制的盒网格共享 `mesh_id` 编号空间，应避开冲突；不再需要的网格用 `forget_mesh(id)` 同时从显存和版本表中移除。
- **可见性剔除与水面**：绘制时按包围盒分别对相机和日光做视锥筛选；水面按分块从远到近绘制，分块中的水面应避免相互穿插。

## 日夜、大气、阴影、点光源与泛光

- **太阳与大气**：`light` 的方向向量指向太阳，负仰角进入夜间。`atmosphere(seconds, fog_distance, quality, exposure, bloom)` 按太阳高度控制天空、雾效与动态水面。
- **质量档位与阴影**：质量 `0`（省电）、`1`（均衡）、`2`（精细）分别以 60%、78%、100% 的边长渲染三维场景，2D 界面始终按全分辨率绘制。均衡和精细档分别使用 1024 与 2048 的近景阴影图，并启用屏幕空间环境遮蔽与低分辨率泛光。
- **局部光源与自发光**：每帧支持最多四盏 `point_light` 照亮附近表面。亮度超过 1 的盒体颜色，或分块材质 `2`，都会产生自发光并参与泛光。
- **合成顺序**：三维场景先执行内置调色与泛光合成，再绘制 2D HUD，最后执行可选的模组全屏后处理着色器。
- **文字绘制**：纯 ASCII 字符使用内置 8×8 等宽位图字体；在 Apple 平台上通过系统字形图集绘制中文，单帧最多缓存 256 个不同的非 ASCII 字符。

## 平滑曲面与程序画风

除了方块，程序还可以交付带法线的平滑网格，并用自己的 WGSL 决定一切表面、天空和调色的样子。`examples/look/` 是一个完整的例子：曲面的岛、成片的草、会挥动的触手、水面，以及一座只在倒影里出现的塔。

- **网格**：`upload_surface` 上传静态曲面，`upload_skinned` 上传带骨骼的曲面，名字带 `_uv` 的版本多一份贴图坐标；`load_mesh` 从资源目录读入同样内容的文件。版本查询、卸载与分块网格共用一套编号。
- **摆放**：`draw_mesh` 按原位画一份；`draw_surface` 可以移动、旋转、缩放和染色，同一网格的多次摆放合成一次实例绘制；`draw_skinned` 每次带一组骨骼矩阵。草和碎石这类不动的东西用 `upload_scatter` 常驻显存，绘制时按平面格子剔除。
- **每帧现给的图元**：`draw_strip` 画三角带，`draw_sparks` 画朝向相机的光点。它们不投影子，光点总是最后画。
- **描边**：`outline` 对之后画的曲面生效，沿法线把背面外推，所以硬棱处的法线要连续。宽度是设定的像素数乘以顶点附加值，附加值为 0 的面不描，也不产生开销；远处先变细，再变淡。外壳比表面略微靠后，浅褶皱里不会割出碎线。
- **镜面与两个世界**：`mirror(y)` 打开水平镜面，倒影以半分辨率单独画一遍，只留相机所在的一侧。`layer` 决定之后的绘制进真实世界、倒影还是两边都进；水面本身应当只放进真实世界。
- **抗锯齿**：换上程序画风后，主画面每个像素取四个采样点，画完在片上直接解析，高亮物体的边缘也保持平滑。倒影和内置画风仍是单个采样点。
- **阴影**：程序画风在大范围阴影图之外多一级近处阴影，自动对准看得见的带骨骼物体，头发投到脸上、衣摆投到腿上的影子都清楚而平滑。没有带骨骼的物体时对准相机前方。倒影与真实世界共用这两级；有只在倒影里出现的投影物时，倒影改用自己的大范围阴影图。
- **半透明**：材质 64 及以上的面，以及染色透明度小于 0.99 的摆放，按包围球最远处从远到近绘制。同一网格内部的面不排序。

`set_look(name, wgsl)` 换上程序的画风，设一次就一直有效，传空文本恢复内置画风。着色器要定义下面四个函数：

```wgsl
fn look_sky(ray: vec3<f32>) -> vec3<f32>                             // 线性 HDR
fn look_move(p: vec3<f32>, material: f32, extra: f32) -> vec3<f32>   // 顶点位移后的世界坐标，影子与倒影也用它
fn look_surface(s: Surface) -> vec4<f32>                             // 预乘透明度的线性 HDR，透明度 0 是纯叠加
fn look_grade(color: vec3<f32>, uv: vec2<f32>) -> vec3<f32>          // 泛光之后，返回显示颜色
```

还可以定义 `fn look_outline(s: Surface) -> vec4<f32>` 决定描边的颜色，透明度会乘到线上，返回 0 的地方不描。`Surface` 的字段如下：

- `world`、`normal`、`view`、`distance`：世界坐标、法线、从眼睛指向表面的方向和距离。法线按上传的样子给出，看到背面时不翻转。
- `color`、`alpha`、`uv`：顶点颜色乘染色再乘贴图，原样给出，不做平方。描边时 `color` 是 `outline` 给的颜色。
- `material`、`extra`：材质编号与附加值。顶点和常驻摆放的附加值 0..127 换算成 0..1，再加上绘制命令给的 `extra`；光点的 `extra` 是形状编号。
- `shadow`、`screen`、`mirrored`：受光程度、0..1 的屏幕坐标，以及是否正在画倒影。

着色器里可以直接调用 `time()`、`eye()`、`light_dir()`、`light_power()`、`ambient()`、`fog_distance()`、`param(i)`（由 `look_param` 设置）、`lamp_light(p, n)`、`reflection(screen)`、`hash21`、`hash31`、`noise2` 和 `noise3`。`reflection` 的透明度表示那里有没有东西挡住天空，没开镜面时返回零。外壳自己的名字都以 `faux_` 开头，程序应避开。

没有用到的部分不产生开销：着色器文本里不出现 `reflection` 就不画倒影，不出现 `shadow` 就不画阴影图。着色器编译不过时，外壳在标准错误里说明原因并退回内置画风，行号按程序自己的文本计算。

着色器里的循环尽量写成 `for (var i = 0; i < 常量; i++)`，循环体里不要改 `i`。这样的循环能证明必定结束，外壳才会放心让驱动优化；只要有一个循环证明不了，整份着色器都会带上保护代码，在苹果 GPU 上可能慢上几倍。

## 声音

`wgpu.sound` 提供实时合成和 Ogg Vorbis 采样播放。将 [sound.fox](api/sound.fox) 加入源文件列表，在表现域调用。

```fx
module demo.chime : view
use std.game.*
use wgpu.gfx.*
use wgpu.sound.*

system ambience in render {
    room(0.6, echo: 0.3)
    drone(0, 400.0, 0.3, 7)
    drone(1, 146.8, 0.3, 4, bright: 0.3)
}
```

- **音符**：`note` 奏一个音，奏完自行衰减。帧长不必迁就节拍，落在两帧之间的音用 `delay` 补上差值。钟、八音盒和拨弦一敲就响，`seconds` 决定多久以后开始收住余音；其余音色按住多久响多久。奏得越响，音色也越亮。
- **持续音**：`drone` 每帧给出目标值，音高、响度和明暗平滑地滑过去；某一帧没有给，或者程序暂停不再送帧，就自己淡出。同一槽位换音色时，旧的淡出、新的淡入。
- **空间**：`room` 与 `master` 给一次就一直有效，不必每帧重复。`damp` 越大声音越发闷，像隔着水，适合潜到水下时用。
- **复音与限幅**：最多同时响 48 个音符，另加 16 个持续音；再多时，最轻的音符先让位。总输出经过柔和的限幅，叠多少个音都不会破音。
- **不合法的参数**：含非有限数、未知音色或槽位的调用不发声，也不影响其他声音。

程序头一次发声时才打开音频设备，用不到声音的程序不碰它。没有设备或设备中途断开时照常运行，设备回来后接着响。桌面外壳用 `cpal` 输出，由默认打开的 `sound` 特性控制；在 Linux 上输出声音需要 ALSA 开发包，使用 `cargo build --locked --no-default-features --features window,alsa` 编译。

`--headless-png` 同时加上 `--sound-wav <文件>`，会把这些帧的声音离线合成为 48 kHz、24 位立体声 WAV，不经过声卡。同样的程序在三种执行引擎下得到同样的样本。[examples/sound/](examples/sound/) 是一段由种子写出来的小曲，换一个种子就是另一首：

```sh
./target/release/faux-wgpu \
  api/input.fox api/gfx.fox api/sound.fox \
  examples/sound/score.fox examples/sound/view.fox \
  --call tune.score.setup \
  --frames 1360 --headless-png out/tune.png --sound-wav out/tune.wav
```

去掉最后一行就在窗口里播放。

## 主要特点

- 图形后端：macOS / iOS 走 Metal，Windows 走 DirectX 12，Linux / Android 走 Vulkan，不嵌入 `WKWebView`、JavaScript 或 WebAssembly。
- 帧通信：创建会话时向解释器登记有返回值的外部函数（如 `wgpu.gfx.Color.*`、`texture_cached`、`mesh_cached`）；没有返回值的绘制调用记成强类型的 `Request` 列表，外壳直接合批渲染 3D 场景与 2D HUD，不经过 JSON 序列化。
- 表现域模组与后处理：模组既可以用 `patch` 改写本体的天空、光照和绘制逻辑，也可以通过 `wgpu.gfx.set_post_shader(name, wgsl)` 提交 WGSL 后处理着色器，由 `wgpu`/`naga` 编译为原生 GPU 管线，不生成 CPU 机器码；着色器校验失败时，外壳隔离该错误并回退到默认直通管线。
- 窗口与离屏模式：支持交互窗口，也支持 `--headless-png` 在无窗口环境下用真实 GPU 离屏渲染导出 PNG，用于自动化与视觉回归检查。

## 目录结构

- `api/`：外壳声明给 Faux 的接口（`gfx.fox` 为 `wgpu.gfx`，`sound.fox` 为 `wgpu.sound`，`input.fox` 为 `wgpu.input`）。
- `apple/`：面向 iOS 与 macOS 的原生 Metal 打包脚本、Swift 界面与默认触控配置（见 [apple/README.md](apple/README.md)）。
- `src/main.rs`：命令行入口、交互窗口事件循环与无头离屏驱动。
- `src/host.rs`：与窗口解耦的 `SessionHost`，统一封装 `interp` / `vm` / `native` 三种后端，负责模拟域故障捕获、原样重试、停用故障模组重开、输出/日志增量转发与原生故障覆盖层。
- `src/layout.rs`：外壳与第二档执行引擎共用的外部类型布局定义。
- `src/tier2.rs`：第二档执行引擎（`faux-vm` 字节码虚拟机与 `faux-native` LLVM AOT 动态库）的外壳适配层，包含零 JSON `Color` 外部函数、`HostInput` 编码与 `HostRequest` 绘制指令转译。
- `src/protocol.rs`：一档 `Color` 等有返回值函数的实现（创建会话时登记）、`HostInput` 编码与 `Session.overlay` 请求解析。
- `src/commands.rs`、`src/surface.rs`：曲面与画风一类命令的解读（各档引擎共用），以及网格数据的校验与整理。
- `src/chunk.rs`：分块面编码校验、包围盒视锥剔除与常驻实例缓冲。
- `src/font8x8.rs`：零依赖内置 8×8 等宽 ASCII 位图字体图集（用于 `draw_text_2d` 与故障覆盖层）。
- `src/renderer.rs`、`src/renderer/`、`src/scene.wgsl`、`src/geometry.wgsl`、`src/look.wgsl`、`src/grade.wgsl`：基于 `wgpu` 的 3D 深度缓冲与分块渲染、天空与日夜大气、近景阴影、点光源、泛光与内置调色、2D 正交 HUD、Apple 系统字形图集以及动态 WGSL 后处理管线。
- `src/sound.rs`、`src/sound/`：声音合成（`tone.rs` 音色、`space.rs` 混响与限幅、`synth.rs` 声部分配）、送命令的无锁队列、桌面声卡输出与离线录音。合成部分不依赖设备，运行时不分配内存、不加锁。
- `examples/sound/`：用随机数种子写出的生成式小曲，乐谱在模拟域（`score.fox`），发声在表现域（`view.fox`）。
- `examples/voxel/`：用 Faux 编写的 3D 体素浮空岛示例（`world.fox` + `view.fox`）与日落胶片后处理模组（`mods/sunset_retro.fox`）。
- `examples/look/`：自定义画风示例，包含平滑曲面、镜面、常驻草地与带骨骼的物体。
- `examples/strider/`：一只在沙丘上散步的四脚长腿兽（`world.fox` + `view.fox`），没有预制动画；落脚、屈膝和身体倾斜由 `std.rig` 现算，飘带和触须由 `std.cloth` 推动，网格也由代码生成，不需要任何素材。
- `tests/`：着色器错误隔离等测试用模组（如 `broken_filter.fox`、`broken_look.fox`）。
- `verify.sh`：编译、单测与无头 GPU 离屏渲染对比验证脚本。

## 输入与绘制接口补充

- `wgpu.input.InputEvent`：除 `Key`、`PointerDelta`、`MouseButton`、`Wheel`、`Tick`、`Resize` 外，还支持：
  - `PointerPos(x, y)`：光标未锁定时上报窗口逻辑像素坐标（与 2D HUD 坐标系一致）。
  - `Text(text)`：键盘文本输入与 IME 提交文本（已过滤控制字符）。
  - `Touch(id, phase, x, y)`：触摸事件（`0=开始` / `1=移动` / `2=结束` / `3=取消`，逻辑像素坐标）。
- `wgpu.gfx` 绘制原语：除 `draw_box` 与 `draw_rect_2d` 外，还支持：
  - `atmosphere(...)` 与 `point_light(...)`：日夜大气、雾效、动态水面、质量档位、曝光、泛光与最多四盏局部点光源。
  - `draw_box_rotated(...)`：按欧拉角 `(rx, ry, rz)`（弧度，绕局部 `X -> Y -> Z` 顺序）旋转的 3D 盒体，支持贴图、半透明排序与 `face_mask`。
  - `draw_box_wireframe(...)`：12 条边的 3D 轴对齐线框盒，用于选框、碰撞箱与调试边界。
  - `draw_text_2d(x, y, text, color, scale = 2.0)`：2D 文本绘制，支持 `\n` 换行；纯 ASCII 使用内置 8×8 等宽位图字体，Apple 平台对中文使用系统字形图集。
  - `draw_rect_2d` 与 `draw_text_2d` 严格按提交顺序混合绘制（相邻同贴图槽位自动合批），先提交的底层文字会被后提交的弹窗或遮罩正确覆盖。
  - `load_texture_smooth(slot, path)`：与 `load_texture` 相同，但线性采样并带逐级缩小图，适合曲面贴图。
  - `draw_round_2d(...)`：圆角矩形与圆，`soft` 指定边缘羽化的宽度，取大值可作光晕。
  - `draw_label_2d(...)`、`draw_label_3d(...)`：用系统字体按物理分辨率画清晰文字，后者画在世界某点的投影处；目前只有 Apple 平台接了系统字体，其他平台退回内置位图。
  - `texture_cached(slot)`：查询当前会话是否已加载过指定贴图槽位，便于无状态表现域跳过重复 `load_texture` 提交。
  - `mesh_cached(mesh_id, rev)` / `begin_mesh(mesh_id, rev)` / `end_mesh()` / `upload_chunk(...)` / `draw_mesh(mesh_id)` / `forget_mesh(mesh_id)`：按版本号常驻 GPU 显存的静态盒网格与分块面网格管理。

## 呈现模式与无头性能分项计时

- `--present-mode <vsync|mailbox|immediate>`：设置窗口模式 GPU 交换链呈现模式（默认 `vsync` 即 `AutoVsync`；`mailbox` 优先选 `Mailbox`、不支持时回退 `AutoNoVsync`；`immediate` 优先选 `Immediate`、不支持时回退 `AutoNoVsync`）。
- `--headless-png <文件> --frames <帧数>`：逐帧执行模拟、视图、命令采集与真实 GPU 渲染，并在结束时输出精确分项平均耗时（第二档打印 `sim` / `view` / `collect` / `gpu` 与总计 ms/帧；第一档打印 `step_sim+view` / `collect` / `gpu` 与总计 ms/帧）。
- `--gpu-times`：离屏模式最后把末帧连画许多遍，报告整帧与各绘制通道 GPU 毫秒数的中位数。
- `--scale <倍数>`：离屏模式一个逻辑像素占几个物理像素，用来按手机的密度检查描边和界面。
- `--shots <起始帧>:<间隔>`：离屏模式沿途连拍，文件名在 `--headless-png` 后面加上帧号。
- `--send-input <[帧:]JSON>`：离屏模式在指定帧（省略帧号时默认第 `0` 帧）向模拟域注入一条 `wgpu.input.InputEvent`，如 `30:{"Key":["KeyE",true]}`，可重复写多次。

## 执行引擎后端（`--backend`、`--aot-cache` 与 AOT 预编译制品包）

外壳支持三档执行引擎与零源码 AOT 预编译制品包，可通过命令行切换（默认 `interp`，保持完全向后兼容）：

- `--backend interp`（默认）：第一档树解释器，支持磁盘存档互通（`--save-dir` / `--load-save` / `F5` / `F9` / `write_save`）。
- `--backend vm`：第二档寄存器字节码虚拟机（`faux-vm`），零 JSON 强类型 `HostRequest` 绘制通信，完整支持与一档互通的 `.fauxsave.json` 磁盘存档读写。
- `--backend native`：第二档 LLVM AOT 原生动态库（`faux-native` + `clang -O3`），按内容 SHA-256 复用磁盘缓存；无模组时将开局入口、模拟系统与表现视图整编为原生机器码，挂载模组时自动执行「本体缓存 AOT + 模组共享世界 VM」混合模式，同样完整支持磁盘存档互通。
- `--aot-cache <目录>`：指定 `native` 后端与导出制品包时使用的 AOT 动态库缓存目录（默认使用系统临时目录下的 `faux-wgpu-aot-cache`）。
- `--export-aot-bundle <目录>`：将源码（含可选 `--mod` 与 `--call` 开局入口）编译并导出为包含预编译动态库与紧凑清单 `bundle.json` 的制品包目录后退出。
- `--aot-bundle <目录>`：零源码、零 `clang` 直接加载预编译 AOT 制品包运行（无需传入 `.fox` 源文件；完整支持窗口模式、无头离屏 `--headless-png`、`--send-input <[帧:]JSON>`、`--save-dir`、`--load-save`、`F5`/`F9` 与 `Shift+R` 重开）。

使用 `native` AOT 后端运行体素示例（用到的 `std/` 模块按 `use` 自动补上，只需传入外壳接口 `api/input.fox`、`api/gfx.fox` 与程序文件）：

```sh
./target/release/faux-wgpu \
  --backend native \
  api/input.fox api/gfx.fox \
  examples/voxel/world.fox examples/voxel/view.fox \
  --call voxel.world.setup \
  --title "Faux Native Voxel (AOT)"
```

导出并零源码、零 `clang` 直载 AOT 预编译制品包：

```sh
# 1. 构建并导出制品包（记录开局入口、视图与故障源码映射）
./target/release/faux-wgpu \
  --export-aot-bundle out/voxel-bundle \
  api/input.fox api/gfx.fox \
  examples/voxel/world.fox examples/voxel/view.fox \
  --call voxel.world.setup

# 2. 无需 .fox 源码与 clang，直接加载制品包运行（支持窗口与 --headless-png / --save-dir / --load-save）
./target/release/faux-wgpu \
  --aot-bundle out/voxel-bundle \
  --save-dir out/saves \
  --title "Faux Native Voxel (AOT Bundle)"
```

## 磁盘存档读写与快捷键

所有后端（`interp` / `vm` / `native` / `--aot-bundle`）统一使用相同的 `.fauxsave.json` 格式并可双向互通：

- `--save-dir <目录>`：指定磁盘存档沙盒目录。启用后，模拟域通过 `std.shell.write_save` 验票提交的快照会原子写入该目录下的 `<槽名>.fauxsave.json`（拒绝绝对路径、`..` 与符号链接逃逸），窗口模式同步开启以下快捷键：
  - `F5`（正常态）：将当前世界状态写入快速存档槽 `quicksave`。
  - `F9`（正常态或故障态）：读取 `quicksave` 并恢复世界状态（在故障态下可直接清故障恢复运行）。
- `--load-save <槽名或文件>`：在窗口模式或无头模式首帧前从指定槽名（配合 `--save-dir`）或存档文件路径恢复状态，并将恢复帧号与兼容性告警输出到标准错误；读档失败时直接报错退出。

## 模拟域故障捕获与恢复

- 正常推进时，外壳将每帧新增的 `std.core.print` 输出与 `std.shell.write_save` 验票日志转发到标准输出，将表现域错误输出到标准错误。
- 无头离屏模式下，若模拟域发生故障，外壳会在标准错误打印中文诊断并立即以非零状态码退出。
- 窗口模式下，若模拟域发生故障，这一帧不会提交、世界停留在帧首；外壳自动释放鼠标锁定、屏蔽游戏输入、在标准错误打印详细诊断，并在上一提交帧画面之上叠加原生故障卡片。故障态快捷键：
  - `R`：原样重试当前故障帧（若仍停在同一处，递增重试计数并提示）。
  - `D`：停用引发故障的模组并重开会话（仅当故障来源于可定位的模组时可用）。
  - `F9`：读取 `quicksave` 并清故障恢复运行（仅在配置了 `--save-dir` 时可用）。
  - `Shift+R`：保留当前启用源码配置重开会话。
  - `Esc`：退出窗口。

## 构建与运行

在仓库根目录或本目录执行（需要 Rust 工具链）：

```sh
cd shell/wgpu
cargo build --release
```

运行体素示例（窗口模式）。示例的湖面和远山按帧从近到远加载，当前按 100 秒一昼夜推进；支持 `WASD` 移动、`Space`/`Shift` 升降、按住鼠标左键拖拽视角、滚轮切换槽位、`T`/`N` 分别切到落日与夜间、`Q` 切换质量档、`R` 单独重建中央分块、`Esc` 退出：

```sh
./target/release/faux-wgpu \
  api/input.fox api/gfx.fox \
  examples/voxel/world.fox examples/voxel/view.fox \
  --call voxel.world.setup \
  --title "Faux Native Voxel"
```

挂入表现域模组 `mods/sunset_retro.fox`（改写天空和光照、增加浮空灯标并挂载 WGSL 日落暖色暗角后处理）：

```sh
./target/release/faux-wgpu \
  api/input.fox api/gfx.fox \
  examples/voxel/world.fox examples/voxel/view.fox \
  --mod examples/voxel/mods/sunset_retro.fox \
  --call voxel.world.setup \
  --title "Faux Native Voxel (Sunset Mod)"
```

## 无头 GPU 验证

```sh
cd shell/wgpu
./verify.sh
```

脚本运行单元测试，并用真实 GPU 离屏渲染 `out/base.png`（无模组）与 `out/modded.png`（挂入 `sunset_retro.fox`），检查两张 PNG 有效且画面存在差异；随后验证越界贴图路径会被拒绝，以及损坏的后处理着色器（`tests/broken_filter.fox`）只会被隔离并回退到默认直通画面。最后在三档引擎里渲染 `examples/look/`，要求画面一致，并检查写错的画风会退回内置画风。

## 贴图路径限制

`load_texture(slot, path)` 的 `path` 只接受资源根目录（`--asset-root`，默认当前目录）下的相对路径。绝对路径、含 `..` 的路径，以及经符号链接指向资源根目录之外的路径，外壳一律拒绝、不加载，并将原因输出到标准错误。

## 模组后处理着色器约定（WGSL）

通过 `wgpu.gfx.set_post_shader(name, wgsl)` 传入的 WGSL 需提供全屏三角形顶点入口 `vs_main(@builtin(vertex_index) idx: u32)` 与片元入口 `fs_main`，并绑定：

```wgsl
@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
```

传入空字符串 `""` 清除自定义后处理并恢复直通输出。

## 只读资源包

`--pack 名称=目录` 可重复指定。宿主在启动时读取目录，拒绝符号链接和非普通文件。`std.assets` 在 `--call` 入口按参数顺序枚举包，在包内按 UTF-8 相对路径排序。路径分隔符为 `/`，禁止空段、`.`、`..`、反斜线和盘符。

```fx
module example.data : sim
use std.assets.*

var recipe: Text = ""

fn setup() {
    for i in 0..pack_count() {
        let file = read_text(i, "recipes/a.json")
        if file.status == 0 { recipe = file.text }
    }
}
```

`pack_name(i)` 和 `pack_digest(i)` 返回包名与内容的 SHA-256，`path_count(i)` 和 `pack_path(i, j)` 枚举包内文件。宿主可通过 `Packs::manifest()` 记录有序摘要。每个文件按路径和内容的顺序计入摘要，每段前为其小端 u64 字节数。

`read_text` 与 `read_bytes` 分别返回 `text` 和 `bytes`，另有 `status`。0 表示成功，1 表示未找到，2 表示非法路径，3 表示非 UTF-8，4 表示已离开初始化阶段。失败时数据为空。重新启动当前会话会复用原始内容，更换文件后需重新挂载。

## 会话间消息

宿主用 `channel::Port::pair(1, 2, [7])` 创建内存回环，把两个端点分别交给两次 `SessionHost::set_port(Some(port))`。两端都只能向对方的频道 7 发送。默认没有端点。`revoke_channel(7)` 可收回本端的发送权限。

```fx
module example.messages : sim
use std.game.*
use std.channel.*

phase update
system exchange in update {
    for ev in inputs::<ChannelEvent>() {
        print(format(ev.sequence))
    }
    if channel_available(2, 7) {
        with t = channel_ticket(2, 7) { send_message(move t, [1, 2, 3]) }
    }
}
```

票只在当前 `with` 块里有效。发送请求在整步提交后按顺序投递，失败的尝试不投递。接收端按入队顺序获取 `peer`、`channel`、`sequence`、`status` 和 `data`。序号从 1 开始，每个接收端单独计数。每条消息最多 65,536 字节，队列最多容纳 256 条消息，另留一个状态槽。状态 0 表示收到消息，1 表示载荷超限，2 表示未授权，3 表示对端队列已满，4 表示断开。状态槽也满时丢弃后续通知。

无头回放可传 `--send-input '{"Channel":[1,7,1,0,[1,2,3]]}'`。回放只注入输入事件，不授予发送权限。

### 采样播放

```fx
if not sample_cached("ui/click.ogg") {
    let loaded = load_sample("ui/click.ogg")
}
play_sample("ui/click.ogg", 0, loud: 0.8, rate: 1.0, pan: 0.0)
```

路径相对于 `--asset-root`，嵌入式宿主在首次推进之前调用 `SessionHost::set_asset_root`。`load_sample` 返回是否加载成功。相同路径复用缓存，加载失败或尚未缓存的样本不发声。支持单声道和立体声，采样率 8–192 kHz。单个文件最多 16 MiB、30 秒，每个会话最多缓存 4,096 个文件和 64 MiB 解码数据。

`play_sample` 每调用一次播放一遍。槽号为 0–63，同一槽只保留最后的播放。`stop_sample(slot)` 停止指定槽。音量范围 0–1，速率范围 0.125–8，声像范围 −1 至 1。读档时的重绘不重放声音。窗口和 `--sound-wav` 使用同一个混音器。
