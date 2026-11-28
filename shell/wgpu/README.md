# Faux 原生 GPU 外壳（`shell/wgpu`）

本目录提供一个不依赖浏览器的跨平台原生宿主外壳 `faux-wgpu`，基于 `wgpu`、`naga` 与 `winit` 构建。它向 Faux 程序提供自己的绘制接口 `wgpu.gfx`（表现域）与输入接口 `wgpu.input`（模拟域），声明位于 `api/` 下，不属于 `std/` 标准库。

主要特点：

- 图形后端：macOS / iOS 走 Metal，Windows 走 DirectX 12，Linux / Android 走 Vulkan，不嵌入 `WKWebView`、JavaScript 或 WebAssembly。
- 帧通信：创建会话时向解释器登记有返回值的外部函数（如 `wgpu.gfx.Color.*`）；没有返回值的绘制调用记成 `Session.overlay` 中的强类型 Rust `Request` 列表，外壳直接合批渲染 3D 场景与 2D HUD，不经过 JSON 序列化。
- 表现域模组与后处理：模组既可以用 `patch` 改写本体的天空、光照和绘制逻辑，也可以通过 `wgpu.gfx.set_post_shader(name, wgsl)` 提交 WGSL 后处理着色器，由 `wgpu`/`naga` 编译为原生 GPU 管线，不生成 CPU 机器码；着色器校验失败时，外壳隔离该错误并回退到默认直通管线。
- 窗口与离屏模式：支持交互窗口（WASD 移动、按住鼠标左键拖拽视角、滚轮切换槽位、ESC 退出），也支持 `--headless-png` 在无窗口环境下用真实 GPU 离屏渲染导出 PNG，用于自动化与视觉回归检查。

## 目录结构

- `api/`：外壳声明给 Faux 的接口（`gfx.fx` 为 `wgpu.gfx`，`input.fx` 为 `wgpu.input`）。
- `src/main.rs`：命令行入口、交互窗口事件循环与无头离屏驱动。
- `src/protocol.rs`：`Color` 等有返回值函数的实现（创建会话时登记）、`Session.overlay` 请求解析与单元测试。
- `src/renderer.rs`：基于 `wgpu` 的 3D 深度缓冲渲染、2D 正交 HUD 与动态 WGSL 后处理管线。
- `examples/voxel/`：全部用 Faux 编写的 3D 体素浮空岛示例（`world.fx` + `view.fx`）与日落胶片后处理模组（`mods/sunset_retro.fx`）。
- `verify.sh`：编译、单测与无头 GPU 离屏渲染对比（本体与挂入模组）验证脚本。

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
