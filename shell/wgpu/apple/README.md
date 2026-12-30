# 原生 Metal 应用

本目录用于把使用 `wgpu.gfx` 与 `wgpu.input` 的 Faux 程序打包成 iOS 和 macOS 原生应用，与 `shell/wgpu` 共用同一套渲染器。应用铺满全屏（iOS 上隐藏状态栏与系统常驻条），在 iOS 上启用高刷新率并按屏幕最高刷新率运行，触控按键和顶部按钮避开圆角与灵动岛等安全区；macOS 端以 60 Hz 定时刷新。

## 打包

在仓库根目录运行 `pack.cjs`，依赖 Apple Silicon、Rust 的三个 arm64 Apple 目标（`aarch64-apple-darwin`、`aarch64-apple-ios`、`aarch64-apple-ios-sim`）、Xcode、XcodeGen 和 Node.js。

源码参数列出游戏本体以及外壳的输入与绘制声明（`shell/wgpu/api/input.fox`、`shell/wgpu/api/gfx.fox`，用到声音时再加上 `shell/wgpu/api/sound.fox`）；本体用到的 `std/` 标准库模块会按 `use` 自动补上，不必手列。每个模组单独给一个 `--mod`。应用名称、标识、资源根、触控描述和输出位置都由调用方指定，路径可以在仓库之外：

```sh
node shell/wgpu/apple/pack.cjs --out shell/wgpu/out/apple --name 岛屿 \
  --call voxel.world.setup --controls shell/wgpu/apple/controls.json \
  --mod shell/wgpu/examples/voxel/mods/sunset_retro.fox \
  shell/wgpu/api/input.fox shell/wgpu/api/gfx.fox \
  shell/wgpu/examples/voxel/world.fox shell/wgpu/examples/voxel/view.fox
```

常用选项：

- `--assets <目录>`：指定贴图等资源根目录（不接受符号链接，也不允许包含输出目录）。
- `--id <标识>`：覆盖默认的包标识符 `org.faux.surface`。
- `--targets <列表>`：从 `sim`、`phone`、`mac` 中挑选要构建的静态库目标，逗号分隔，默认全部构建。

请使用专用输出目录。每次打包都会在输出目录内新建一个 `Content-*` 目录，并将当前匹配的界面源码和桥接头与静态库一同复制进去；工程只引用最新一次生成的目录，旧目录可按需清理。本体以静态入口与候选清单同批链接，模组只打包为核心形数据，不在设备上装载动态代码。

修改本体或模组后需要重新打包；如果要替换本体，请为准备运行的所有目标重新打包。在 Xcode 中打开输出目录里的 `Surface.xcodeproj`，模拟器与手机选 `SurfacePhone`，Mac 选 `SurfaceMac`。运行后点击左上角按钮可以开关帧耗时显示、勾选模组或重新开局。

## 触控

不传 `--controls` 时，屏幕触点原样发送为 `Touch` 事件。

传入 JSON 配置后，触点坐标以整个画面为准，按键的位置从安全区边缘算起，网格从画面中心或底边算起。坐标和尺寸单位为逻辑点；摇杆与按钮由此避开圆角和灵动岛等安全区，画面本身仍铺满全屏。

- `stick`：虚拟摇杆，含中心偏移 `x`、`y`、半径 `r` 和四个方向键名 `keys`（依次为上、下、左、右）。`x`、`y` 为非负数时从安全区左边或上边算起，为负数时从安全区右边或下边算起。
- `buttons`：按钮列表，位置规则与 `stick` 相同。每项可设 `label`，并任选 `key`、`mouse` 或 `wheel`；`always: true` 表示光标解锁时仍显示并响应。
- `sensitivity`：拖拽视角时每逻辑点对应的弧度。未设置时，未命中按键与网格的触点按原始 `Touch` 发送；设置后，光标锁定时发送 `PointerDelta`，光标解锁时发送绝对 `PointerPos` 与鼠标左键事件。
- `grids`：可点击网格列表，每项指定 `locked`（在光标锁定还是解锁态生效）、`anchor`（`center` 或 `bottom`）、`x`、`y`（从画面中心或底边中点到网格左上角的偏移）、`step`（格宽）、`columns`、`rows` 和起始编号 `first`。命中格子按行从 `first` 起编号；提供 `prefix` 时模拟该前缀加编号的按键按下与抬起，否则发送对应编号的 `Wheel` 事件。

## 声音

程序用到 `wgpu.sound` 并头一次发声时，应用才启动音频。声音跟随静音键，不打断其他应用正在播放的音乐；切到后台先淡出再停，回到前台、来电结束、插拔耳机或换了输出设备以后接着响。没有可用的输出设备时应用照常运行。

## 验证与基准

应用支持以下启动参数：

- `--all-mods`：启动时启用全部内置模组（非基准模式有效）。
- `--stats`：在顶部显示帧间隔、模拟耗时和表现耗时。
- `--tap x y`：在运行首帧后按画面逻辑坐标重放一次点击，可重复给出。
- `--verify`：在模拟器或 Mac 上依次对照无模组和全开各 120 帧与参考实现逐帧一致；可在触控配置的 `verify` 二维数组里按帧提供输入事件。
- `--benchmark`：使用固定步长（1/60 秒）先测无模组、再测全开，每组预热 90 帧后收集 180 帧。正式测量应在前台保持屏幕解锁。

基准模式下，控制台每组输出一行 `FAUX_BENCH` JSON，最后输出 `FAUX_BENCH_OK`。各耗时项单位为毫秒，报告中位数（`p50`）与 `p95`：

- `sim_ms`：输入编码与模拟耗时。
- `view_ms`：表现域计算与绘制命令采集耗时。
- `upload_ms`：更新常驻网格的耗时。
- `submit_ms`：CPU 录制绘制命令与提交的耗时（包含 `upload_ms`）。
- `wait_ms`：提交后到同步完成的墙钟时间，包含时间戳读回（如有）。
- `draw_ms`：包含提交、同步等待与读回的总耗时。
- `gpu_ms`：首尾绘制通道的 GPU 时间戳差值（不可用时为 `null`）。
- `resident_chunks`、`visible_chunks`：末帧常驻与通过相机视锥剔除的分块数。
- `warmup_peak_upload_ms`：预热期更新常驻网格的单帧最大耗时。

上述各项耗时存在重叠，不能直接相加。基准模式为了逐帧读数会串行等待 GPU 完成，正常游玩时不等待。
