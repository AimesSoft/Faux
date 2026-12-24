# 原生 Metal 应用

在仓库根目录运行。依赖 Apple Silicon、Rust 的三个 arm64 Apple 目标、Xcode、XcodeGen 和 Node.js。源码参数是完整的本体清单，包括使用的标准库、输入与绘制声明。每个模组单独给一个 `--mod`。应用名称、标识、资源根、触控描述和输出位置由调用方决定，路径可在仓库外。

```sh
node shell/wgpu/apple/pack.cjs --out shell/wgpu/out/apple --name 岛屿 \
  --call voxel.world.setup --controls shell/wgpu/apple/controls.json \
  --mod shell/wgpu/examples/voxel/mods/sunset_retro.fx \
  std/core.fx std/shell.fx shell/wgpu/api/input.fx shell/wgpu/api/gfx.fx \
  shell/wgpu/examples/voxel/world.fx shell/wgpu/examples/voxel/view.fx
```

可加 `--assets 目录`（相对贴图路径以此为根，不接受符号链接）、`--id 标识`、`--targets sim,phone,mac`（只构建其中选定的静态库）。用专用输出目录。每次打包在其中新建 Content 目录；工程引用最新资源，之前的目录可按需清理。改本体或模组后要重新打包。静态入口与清单同批链接；模组只带核心形数据，不装载动态代码。打开输出目录里的 Surface.xcodeproj，模拟器与手机选 SurfacePhone，Mac 选 SurfaceMac。左上角的按钮可显示耗时、选择模组和重开。

## 触控

不传配置时原样发送 Touch。传入 JSON 后，坐标和尺寸用安全区内的逻辑点，按钮中心 x、y 为负表示从右边或下边算起。stick.keys 依次为上、下、左、右。buttons 每项任选 key、mouse、wheel；always 指定光标解锁时仍可用。sensitivity 指定每点对应的弧度，解锁后转为绝对指针和左键。grids 定义可点击网格：locked 选择光标状态，anchor 为 center 或 bottom，x、y 为从中心或底边中点到网格左上角的偏移；step 为格宽，columns、rows 为列、行数。按行编号从 first 开始，提供 prefix 则模拟该前缀加编号的键，否则发相应滚轮值。

## 验证

启动参数 `--all-mods` 全开，`--stats` 显示帧间隔、模拟和表现耗时，`--tap x y` 可重复给出以重放触控。模拟器或 Mac 上的 `--verify` 依次对照无模组和全开各 120 帧，可在配置的 verify 二维数组逐帧给出输入事件。基准 `--benchmark` 用固定步长，先无模组，再全开，每组预热 30 帧后收集 180 帧。正式测量应在前台保持屏幕解锁。
