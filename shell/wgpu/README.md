# Faux 跨平台原生 GPU 外壳（`shell/wgpu`）

本目录提供一个独立于浏览器的跨平台原生宿主外壳 `faux-wgpu`，基于 `wgpu` + `naga` + `winit` 构建，直接履行它自己的接口 `wgpu.gfx`（表现域）与 `wgpu.input`（模拟域），声明在 `api/` 下：

- **真正跨平台原生 GPU**：同一套代码在 macOS / iOS 走 Metal，Windows 走 DirectX 12，Linux / Android 走 Vulkan，无需嵌入 `WKWebView`、JavaScript 或 WebAssembly。
- **零 JSON 帧通信**：直接读取 `Session.overlay` 中的强类型 Rust `Request` 流合批渲染 3D 场景与 2D HUD，不经过每帧 JSON 序列化。
- **模组可插拔 3D 与 WGSL 后处理**：表现域模组既可以用 `patch` 改写本体光照/天空/绘制逻辑，也可以通过 `wgpu.gfx.set_post_shader(name, wgsl)` 提交 WGSL 后处理着色器，由 `wgpu`/`naga` 编译为原生 GPU 管线，不产生任何 CPU 机器码（无 JIT 权限需求）；若模组着色器校验失败，外壳会自动隔离并回退到默认直通管线。
- **交互窗口 + 无头 GPU 离屏导出**：支持交互窗口（WASD 移动、按住鼠标左键拖拽视角、滚轮切换槽位、ESC 退出），也支持 `--headless-png` 在无窗口环境下用真实 GPU 离屏渲染并导出 PNG，用于自动化与视觉回归验证。

## 目录结构

- `api/`：外壳提供给 Faux 的接口声明（`gfx.fx` 为 `wgpu.gfx`，`input.fx` 为 `wgpu.input`）。
- `src/main.rs`：命令行入口、交互窗口事件循环与无头离屏驱动。
- `src/protocol.rs`：`Color` 等有返回值函数的实现（创建会话时登记）、`Session.overlay` 零 JSON 渲染指令解析与单元测试。
- `src/renderer.rs`：基于 `wgpu` 的 3D 深度缓冲渲染、2D 正交 HUD 与动态 WGSL 后处理管线。
- `examples/voxel/`：100% 纯 Faux 编写的 3D 体素浮空岛示例（`world.fx` + `view.fx`）与日落胶片后处理模组（`mods/sunset_retro.fx`）。
- `verify.sh`：一键编译、单测、无头 GPU 离屏渲染对比（本体 vs 挂入模组）验证脚本。

## 构建与运行

在仓库根目录或本目录执行（需要 Rust 工具链）：

```sh
cd shell/wgpu
cargo build --release
```

运行纯 Faux 3D 体素示例（窗口模式）：

```sh
./target/release/faux-wgpu \
  ../../std/core.fx ../../std/shell.fx api/input.fx api/gfx.fx \
  examples/voxel/world.fx examples/voxel/view.fx \
  --call voxel.world.setup \
  --title "Faux Native Voxel"
```

挂入表现域模组 `mods/sunset_retro.fx`（改写天空/光照、增加浮空灯塔并挂载 WGSL 日落暖色暗角后处理）：

```sh
./target/release/faux-wgpu \
  ../../std/core.fx ../../std/shell.fx api/input.fx api/gfx.fx \
  examples/voxel/world.fx examples/voxel/view.fx \
  --mod examples/voxel/mods/sunset_retro.fx \
  --call voxel.world.setup \
  --title "Faux Native Voxel (Sunset Mod)"
```

## 无头 GPU 验证

直接运行：

```sh
cd shell/wgpu
./verify.sh
```

脚本会执行单元测试，并用真实 GPU 离屏渲染 `out/base.png`（无模组）与 `out/modded.png`（挂入 `sunset_retro.fx`），校验两张 PNG 有效且渲染结果确实因模组补丁与后处理着色器产生差异；最后挂一个试图读资源根目录之外贴图的模组，确认外壳拒绝了它。

## 贴图路径

`load_texture(slot, path)` 的 `path` 是资源根目录（`--asset-root`，默认当前目录）下的相对路径。绝对路径、含 `..` 的路径，以及经符号链接指到资源根目录之外的路径，外壳一律拒绝、不加载，并把原因打印在标准错误上。

## 模组后处理着色器约定（WGSL）

通过 `wgpu.gfx.set_post_shader(name, wgsl)` 传入的 WGSL 需提供全屏三角形顶点入口 `vs_main(@builtin(vertex_index) idx: u32)` 与片元入口 `fs_main`，并绑定：

```wgsl
@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
```

传入空字符串 `""` 可清除自定义后处理并恢复直通输出。
