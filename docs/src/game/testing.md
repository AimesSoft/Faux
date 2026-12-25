# 不开窗口测试游戏

本页介绍如何用 `faux-wgpu` 在不开窗口的情况下离屏推进游戏并导出画面、连拍与声音，如何在指定帧注入输入事件，如何切换执行引擎或观察 GPU 绘制耗时，以及这种离屏运行与 `fauxc run` 之间的区别。

## 离屏推进并导出画面

给 `faux-wgpu` 传入 `--headless-png <文件>` 后，外壳不会弹出窗口，而是使用真实 GPU 离屏渲染，推进指定帧数后把末帧保存为 PNG：

```text
faux-wgpu shell/wgpu/api/input.fx shell/wgpu/api/gfx.fx \
    shell/wgpu/examples/voxel/world.fx shell/wgpu/examples/voxel/view.fx \
    --call voxel.world.setup \
    --headless-png out/voxel.png --frames 30 --step 0.05
```

常用的离屏控制参数包括：

- `--frames <帧数>`：一共推进多少帧（默认 `10`）。
- `--step <秒>`：每帧向模拟域送入的 `Tick` 时间步长，单位为秒（默认 `0.05`，范围在 `0` 到 `1` 之间）。第 `0` 帧开头还会自动送入一条按当前视口宽高计算的 `Resize` 事件。
- `--width <像素>`、`--height <像素>`、`--scale <倍数>`：输出图片尺寸（默认 `960` × `600`）以及一个逻辑像素对应的物理像素倍数（默认 `1`，按高密度屏幕检查界面与描边时可设为 `2` 或 `3`）。
- `--call <模块.函数>`、`--mod <模组.fx>`、`--asset-root <目录>`、`--save-dir <目录>`、`--load-save <槽名或文件>`：与窗口模式相同，用于指定开局函数、挂载模组、设置资源目录以及测试存档读写。

离屏运行期间，模拟域提交的 `std.core.print` 输出与存档日志会打印到标准输出，表现域错误打印到标准错误；如果模拟域触发故障，程序会立即把故障位置打印到标准错误并以非零退出码结束。

## 切换引擎与沿途连拍

用 `--backend` 可以在三种执行引擎之间切换：

- `--backend interp`（默认）：参考解释器。
- `--backend vm`：快速解释器。
- `--backend native`：原生代码（挂入模组时自动混合执行）。

对同一套源码与输入分别用三种引擎运行，可以检查画面、输出与声音是否一致。

如果想观察一段过程而不只看最后一帧，加上 `--shots <起始帧>:<间隔>` 沿途连拍。帧号从推进完第 `1` 帧起算，写出的文件名在 `--headless-png` 去掉扩展名后拼上四位帧号。例如搭配 `--headless-png out/voxel.png --frames 30 --shots 10:10`，会在推进完第 10、20、30 帧后依次保存 `out/voxel-0010.png`、`out/voxel-0020.png`、`out/voxel-0030.png`，最后照常写出 `out/voxel.png`。

## 在指定帧送入输入

`--send-input` 用于在离屏运行中向模拟域注入 `wgpu.input.InputEvent`，格式为 `[帧:]JSON`：

- 帧号从 `0` 开始，写在冒号前面，例如 `--send-input '30:{"Key":["KeyE",true]}'` 在第 30 帧按下 `E` 键。
- 省略帧号时默认在第 `0` 帧送入，例如 `--send-input '{"Key":["KeyT",true]}'`。
- 可以重复写多次，在同一帧送入多条事件，或在不同帧串联“按下—等待—松开”的完整交互：

```text
faux-wgpu shell/wgpu/api/input.fx shell/wgpu/api/gfx.fx \
    shell/wgpu/examples/voxel/world.fx shell/wgpu/examples/voxel/view.fx \
    --call voxel.world.setup \
    --headless-png out/move.png --frames 60 --step 0.05 \
    --send-input '10:{"Key":["KeyW",true]}' \
    --send-input '30:{"Key":["KeyW",false]}' \
    --send-input '30:{"Key":["KeyT",true]}'
```

输入事件的 JSON 形状与 `shell/wgpu/api/input.fx` 中 `wgpu.input.InputEvent` 的九个变体一一对应，均为单键对象 `{"变体名":[参数…]}`：

| `InputEvent` 变体 | JSON 示例 | 含义 |
| :--- | :--- | :--- |
| `Key(Text, bool)` | `{"Key":["KeyE",true]}` | 按键事件，键名如 `"KeyW"`、`"Space"`，`true` 为按下、`false` 为松开 |
| `PointerDelta(fix, fix)` | `{"PointerDelta":[0.1,-0.05]}` | 鼠标或右摇杆的相对视角增量 |
| `PointerPos(fix, fix)` | `{"PointerPos":[320.0,200.0]}` | 光标在窗口内的逻辑像素坐标（左上角原点） |
| `MouseButton(i32, bool)` | `{"MouseButton":[0,true]}` | 鼠标按键（`0` 左键、`1` 中键、`2` 右键）与按下或松开 |
| `Wheel(i32)` | `{"Wheel":[1]}` | 滚轮步进，正负表示方向 |
| `Text(Text)` | `{"Text":["abc"]}` | 键盘文本输入与输入法提交文本 |
| `Touch(i32, i32, fix, fix)` | `{"Touch":[1,0,120.0,240.0]}` | 触摸事件：触点编号、阶段（`0` 开始、`1` 移动、`2` 结束、`3` 取消）、逻辑像素坐标 `(x, y)` |
| `Tick(fix)` | `{"Tick":[0.05]}` | 帧时间步长（秒）；离屏模式每帧末尾已自动附加，通常不必手写 |
| `Resize(i32, i32)` | `{"Resize":[960,600]}` | 逻辑视口宽高（像素）；离屏模式第 `0` 帧开头已自动送入一次 |

## 导出声音与查看绘制耗时

- `--sound-wav <文件>`：与 `--headless-png` 一起使用，将这批帧里由 `wgpu.sound` 合成的声音离线写成 48 kHz、24 位立体声 WAV，不打开音频设备，也不依赖声卡：

```text
faux-wgpu shell/wgpu/api/input.fx shell/wgpu/api/gfx.fx shell/wgpu/api/sound.fx \
    shell/wgpu/examples/sound/score.fx shell/wgpu/examples/sound/view.fx \
    --call tune.score.setup \
    --frames 600 --step 0.05 \
    --headless-png out/tune.png --sound-wav out/tune.wav
```

- `--gpu-times`：离屏推进结束后，把末帧连续重画多遍，统计整帧与各绘制通道 GPU 毫秒数的中位数（需要 GPU 支持时间戳查询）。即使不加 `--gpu-times`，离屏运行结束时也会打印模拟、表现、命令采集与 GPU 提交的平均分项耗时。

要查看全部命令行选项与默认值，可以直接运行：

```text
faux-wgpu --help
```

## 与 `fauxc run` 的区别

`fauxc run` 和 `faux-wgpu --headless-png` 都能在不弹出窗口的情况下推进帧与注入输入，但侧重点不同：

| 对比项 | `fauxc run` | `faux-wgpu --headless-png` |
| :--- | :--- | :--- |
| 画面与声音 | 没有 GPU 渲染器，也不合成声音；表现域绘制调用只记成请求列表 | 使用真实 GPU 离屏渲染 PNG，并可用 `--sound-wav` 离线导出声音 |
| 状态导出 | 支持 `--dump`，结束时以 JSON 打印模块状态、实体、组件、注册表、事件、输出与日志 | 不导出整份状态 JSON，仅转发 `print` 输出、存档日志与故障信息 |
| 输入写法 | `--input 帧:类型:JSON`，可送入程序定义的任意输入类型 | `--send-input [帧:]JSON`，固定对应 `wgpu.input.InputEvent` |
| 执行引擎 | 使用参考解释器 | 支持 `--backend interp\|vm\|native` 切换三种引擎 |
| 适用场景 | 测模拟逻辑、数值、事件、存档、模组补丁与精确状态断言 | 测渲染画面、着色器、连拍动画、声音输出、交互时序、绘制耗时与引擎一致性 |

`fauxc run` 的完整参数、输入格式与 `--dump` 字段说明见 [编译器 `fauxc`](../reference/compiler.md)。

接下来读什么：进入“写模组”一章，从 [第一个模组：纯内容包](../mods/first-mod.md) 开始。
