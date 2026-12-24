# Faux 原生 GPU 外壳（`shell/wgpu`）

本目录提供一个不依赖浏览器的跨平台原生宿主外壳 `faux-wgpu`，基于 `wgpu`、`naga` 与 `winit` 构建。它向 Faux 程序提供自己的绘制接口 `wgpu.gfx`（表现域）与输入接口 `wgpu.input`（模拟域），声明位于 `api/` 下，不属于 `std/` 标准库。

在 iOS 和 macOS 上发静态链接的原生应用，见 [Apple 打包与触控配置](apple/README.md)。两种应用与桌面命令行共用本目录的渲染器。示例的湖面和远山按帧从近到远加载，T、N 分别切换到落日与夜间，Q 切换质量，R 单独重建中央块。当前按 100 秒一昼夜推进。

## 绘制一片分块地形

程序在表现域生成外露面。用 `mesh_cached(id, rev)` 查询，未命中才调用一次 `upload_chunk(id, rev, x, y, z, faces)`。下面两个面组成一块顶面和一面侧墙：

```fx
if not mesh_cached(7, 1) {
    let faces: [i32] = [65536, 4112, 4423501, 33558528, 272, 3495260]
    upload_chunk(7, 1, 0, 0, 0, faces)
}
draw_mesh(7)
```

数组每三字一个面，字节编码和四角遮蔽顺序见 [gfx.fx](api/gfx.fx)。世界原点加面偏移须落在有符号 16 位内。每面占 16 字节显存，顶点着色器展开两个三角形。旧式盒网格和分块共享编号，应避开冲突；卸载用 `forget_mesh`。绘制时按包围盒分别筛选相机和日光可见集；水面按块从远到近绘制。分块中的水面应避免相互穿插。

`light` 的向量指向太阳。`atmosphere(秒, 雾距离, 质量, 曝光, 泛光)` 按太阳高度控制日夜，质量 0/1/2 分别以 60%/78%/100% 的边长画三维场景，界面始终全分辨率。均衡和精细档分别使用 1024 和 2048 的近景阴影图，并启用屏幕空间遮蔽和低分辨率泛光。使用最多四盏 `point_light` 照亮附近表面，亮度超过 1 的盒体颜色或分块材质 2 产生自发光。内置调色后绘制 HUD，再执行可选模组全屏着色器。Apple 平台用系统字形图集绘制中文；单帧最多 256 个不同的非 ASCII 字符。

主要特点：

- 图形后端：macOS / iOS 走 Metal，Windows 走 DirectX 12，Linux / Android 走 Vulkan，不嵌入 `WKWebView`、JavaScript 或 WebAssembly。
- 帧通信：创建会话时向解释器登记有返回值的外部函数（如 `wgpu.gfx.Color.*`）；没有返回值的绘制调用记成 `Session.overlay` 中的强类型 Rust `Request` 列表，外壳直接合批渲染 3D 场景与 2D HUD，不经过 JSON 序列化。
- 表现域模组与后处理：模组既可以用 `patch` 改写本体的天空、光照和绘制逻辑，也可以通过 `wgpu.gfx.set_post_shader(name, wgsl)` 提交 WGSL 后处理着色器，由 `wgpu`/`naga` 编译为原生 GPU 管线，不生成 CPU 机器码；着色器校验失败时，外壳隔离该错误并回退到默认直通管线。
- 窗口与离屏模式：支持交互窗口（WASD 移动、按住鼠标左键拖拽视角、滚轮切换槽位、ESC 退出），也支持 `--headless-png` 在无窗口环境下用真实 GPU 离屏渲染导出 PNG，用于自动化与视觉回归检查。

## 目录结构

- `api/`：外壳声明给 Faux 的接口（`gfx.fx` 为 `wgpu.gfx`，`input.fx` 为 `wgpu.input`）。
- `src/main.rs`：命令行入口、交互窗口事件循环与无头离屏驱动。
- `src/host.rs`：与窗口解耦的 `SessionHost`，统一封装 `interp` / `vm` / `native` 三种后端，负责模拟域故障捕获、原样重试、停用故障模组重开、输出/日志增量转发与原生故障覆盖层。
- `src/tier2.rs`：第二档执行引擎（`faux-vm` 字节码虚拟机与 `faux-native` LLVM AOT 动态库）的外壳适配层，包含零 JSON `Color` 外部函数、`HostInput` 编码与 `HostRequest` 绘制指令转译。
- `src/protocol.rs`：一档 `Color` 等有返回值函数的实现（创建会话时登记）、`HostInput` 编码与 `Session.overlay` 请求解析。
- `src/font8x8.rs`：零依赖内置 8×8 等宽 ASCII 位图字体图集（用于 `draw_text_2d` 与故障覆盖层）。
- `src/renderer.rs`：基于 `wgpu` 的 3D 深度缓冲渲染（旋转盒体、3D 线框盒）、2D 正交 HUD/文本与动态 WGSL 后处理管线。
- `examples/voxel/`：全部用 Faux 编写的 3D 体素浮空岛示例（`world.fx` + `view.fx`）与日落胶片后处理模组（`mods/sunset_retro.fx`）。
- `verify.sh`：编译、单测与无头 GPU 离屏渲染对比（本体与挂入模组）验证脚本。

## 输入与绘制接口补充

- `wgpu.input.InputEvent`：除 `Key`、`PointerDelta`、`MouseButton`、`Wheel`、`Tick`、`Resize` 外，还支持：
  - `PointerPos(x, y)`：光标未锁定时上报窗口逻辑像素坐标（与 2D HUD 坐标系一致）。
  - `Text(text)`：键盘文本输入与 IME 提交文本（已过滤控制字符）。
  - `Touch(id, phase, x, y)`：触摸事件（`0=开始` / `1=移动` / `2=结束` / `3=取消`，逻辑像素坐标）。
- `wgpu.gfx` 绘制原语：除 `draw_box` 与 `draw_rect_2d` 外，还支持：
  - `draw_box_rotated(...)`：按欧拉角 `(rx, ry, rz)`（弧度，绕局部 `X -> Y -> Z` 顺序）旋转的 3D 盒体，支持贴图、半透明排序与 `face_mask`。
  - `draw_box_wireframe(...)`：12 条边的 3D 轴对齐线框盒，用于选框、碰撞箱与调试边界。
  - `draw_text_2d(x, y, text, color, scale = 2.0)`：基于内置 8×8 等宽 ASCII 位图字体的 2D 文本绘制，支持 `\n` 换行。
  - `draw_rect_2d` 与 `draw_text_2d` 严格按提交顺序混合绘制（相邻同贴图槽位自动合批），先提交的底层文字会被后提交的弹窗或遮罩正确覆盖。
  - `texture_cached(slot)`：查询当前会话是否已加载过指定贴图槽位，便于无状态表现域跳过重复 `load_texture` 提交。
  - `mesh_cached(mesh_id, rev)` / `begin_mesh(mesh_id, rev)` / `end_mesh()` / `draw_mesh(mesh_id)`：按版本号常驻 GPU 显存的静态 3D 网格缓存，支持不透明分槽零拷贝直绘与静态/动态半透明面统一深度排序。

## 呈现模式与无头性能分项计时

- `--present-mode <vsync|mailbox|immediate>`：设置窗口模式 GPU 交换链呈现模式（默认 `vsync` 即 `AutoVsync`；`mailbox` 优先选 `Mailbox`、不支持时回退 `AutoNoVsync`；`immediate` 优先选 `Immediate`、不支持时回退 `AutoNoVsync`）。
- `--headless-png <文件> --frames <帧数>`：逐帧执行模拟、视图、命令采集与真实 GPU 渲染，并在结束时输出精确分项平均耗时（第二档打印 `sim` / `view` / `collect` / `gpu` 与总计 ms/帧；第一档打印 `step_sim+view` / `collect` / `gpu` 与总计 ms/帧）。

## 执行引擎后端（`--backend`、`--aot-cache` 与 AOT 预编译制品包）

外壳支持三档执行引擎与零源码 AOT 预编译制品包，可通过命令行切换（默认 `interp`，保持完全向后兼容）：

- `--backend interp`（默认）：第一档树解释器，支持磁盘存档互通（`--save-dir` / `--load-save` / `F5` / `F9` / `write_save`）。
- `--backend vm`：第二档寄存器字节码虚拟机（`faux-vm`），零 JSON 强类型 `HostRequest` 绘制通信，完整支持与一档互通的 `.fauxsave.json` 磁盘存档读写。
- `--backend native`：第二档 LLVM AOT 原生动态库（`faux-native` + `clang -O3`），按内容 SHA-256 复用磁盘缓存；无模组时将开局入口、模拟系统与表现视图整编为原生机器码，挂载模组时自动执行「本体缓存 AOT + 模组共享世界 VM」混合模式，同样完整支持磁盘存档互通。
- `--aot-cache <目录>`：指定 `native` 后端与导出制品包时使用的 AOT 动态库缓存目录（默认使用系统临时目录下的 `faux-wgpu-aot-cache`）。
- `--export-aot-bundle <目录>`：将源码（含可选 `--mod` 与 `--call` 开局入口）编译并导出为包含预编译动态库与紧凑清单 `bundle.json` 的制品包目录后退出。
- `--aot-bundle <目录>`：零源码、零 `clang` 直接加载预编译 AOT 制品包运行（无需传入 `.fx` 源文件；完整支持窗口模式、无头离屏 `--headless-png`、`--send-input`、`--save-dir`、`--load-save`、`F5`/`F9` 与 `Shift+R` 重开）。

使用 `native` AOT 后端运行体素示例：

```sh
./target/release/faux-wgpu \
  --backend native \
  ../../std/core.fx ../../std/shell.fx api/input.fx api/gfx.fx \
  examples/voxel/world.fx examples/voxel/view.fx \
  --call voxel.world.setup \
  --title "Faux Native Voxel (AOT)"
```

导出并零源码、零 `clang` 直载 AOT 预编译制品包：

```sh
# 1. 构建并导出制品包（记录开局入口、视图与故障源码映射）
./target/release/faux-wgpu \
  --export-aot-bundle out/voxel-bundle \
  ../../std/core.fx ../../std/shell.fx api/input.fx api/gfx.fx \
  examples/voxel/world.fx examples/voxel/view.fx \
  --call voxel.world.setup

# 2. 无需 .fx 源码与 clang，直接加载制品包运行（支持窗口与 --headless-png / --save-dir / --load-save）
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

运行体素示例（窗口模式）：

```sh
./target/release/faux-wgpu \
  ../../std/core.fx ../../std/shell.fx api/input.fx api/gfx.fx \
  examples/voxel/world.fx examples/voxel/view.fx \
  --call voxel.world.setup \
  --title "Faux Native Voxel"
```

挂入表现域模组 `mods/sunset_retro.fx`（改写天空和光照、增加浮空灯塔并挂载 WGSL 日落暖色暗角后处理）：

```sh
./target/release/faux-wgpu \
  ../../std/core.fx ../../std/shell.fx api/input.fx api/gfx.fx \
  examples/voxel/world.fx examples/voxel/view.fx \
  --mod examples/voxel/mods/sunset_retro.fx \
  --call voxel.world.setup \
  --title "Faux Native Voxel (Sunset Mod)"
```

## 无头 GPU 验证

```sh
cd shell/wgpu
./verify.sh
```

脚本运行单元测试，并用真实 GPU 离屏渲染 `out/base.png`（无模组）与 `out/modded.png`（挂入 `sunset_retro.fx`），检查两张 PNG 有效且画面因模组补丁与后处理着色器产生差异；最后挂入一个试图读取资源根目录之外贴图的模组，确认外壳拒绝加载。

## 贴图路径限制

`load_texture(slot, path)` 的 `path` 只接受资源根目录（`--asset-root`，默认当前目录）下的相对路径。绝对路径、含 `..` 的路径，以及经符号链接指向资源根目录之外的路径，外壳一律拒绝、不加载，并将原因输出到标准错误。

## 模组后处理着色器约定（WGSL）

通过 `wgpu.gfx.set_post_shader(name, wgsl)` 传入的 WGSL 需提供全屏三角形顶点入口 `vs_main(@builtin(vertex_index) idx: u32)` 与片元入口 `fs_main`，并绑定：

```wgsl
@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
```

传入空字符串 `""` 清除自定义后处理并恢复直通输出。
