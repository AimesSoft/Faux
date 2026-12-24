# 运行《潮庭》

《潮庭》是随仓库附带的示范游戏，完整用 Faux 编写，包含 8 个示范模组。本页介绍如何在命令行和浏览器里运行《潮庭》，每个模组打开后能看到什么变化，以及如何亲手触发并观察模拟故障回滚与越权存档拦截。

## 在命令行运行

在仓库根目录先编译命令行工具 `fauxc`（若已编译可直接使用 `compiler/target/release/fauxc`）：

```text
cargo build --release --manifest-path compiler/Cargo.toml
```

### 运行本体

传入标准库与游戏本体源文件，指定开局函数 `tidegarden.setup.new_game` 和要推进的帧数：

```text
./compiler/target/release/fauxc run std/*.fx demo/src/game/*.fx \
    --call tidegarden.setup.new_game \
    --frames 60
```

### 装上模组并查看状态

用 `--mod` 挂入一个或多个模组，加上 `--dump` 可以在结束时把完整会话状态（含注册表、模块状态、实体、日志、任务数和已装模组）以 JSON 打印出来：

```text
./compiler/target/release/fauxc run std/*.fx demo/src/game/*.fx \
    --mod demo/src/mods/deepcurrent.fx \
    --mod demo/src/mods/concentrate.fx \
    --mod demo/src/mods/symbiosis.fx \
    --call tidegarden.setup.new_game \
    --frames 60 --dump
```

`--mod` 可以重复写多次；没有显式 `order` 约束的补丁按装载次序叠放，命令行里靠前的模组在外层。也可以通过 `--input` 在指定帧送入玩家指令（如种植、拆除、换滤养分或存档），JSON 写法见 [编译器 `fauxc`](../reference/compiler.md)。

## 在浏览器里运行

浏览器版本把 `fauxc` 的检查器、织入器和参考解释器编译成 WebAssembly，游戏和模组的 `.fx` 源码直接在页面里编译并逐帧解释执行，画面层只读取每帧输出的只读快照。

构建前需要已安装 Node.js 和 Rust 的 `wasm32-unknown-unknown` 编译目标（如未安装，可先执行 `rustup target add wasm32-unknown-unknown`）。随后在 `demo/view` 目录安装依赖并构建：

```text
cd demo/view
npm install
npm run build
```

构建完成后，直接在浏览器打开 `demo/view/index.html` 即可（也可以用任意本地静态文件服务器访问 `demo/view` 目录）。

### 页面操作说明

- 画面操作：鼠标拖动旋转视角，滚轮缩放；选中底部工具栏中的一项工具后，点击海底格子执行对应指令（种植礁体、换滤的养分、拆除）。
- 状态显示：左上显示当前帧号；右上显示潮汐表盘、潮次与风暴倒计时；左下显示养分、辉露分数与水中微粒数；右下显示每只游鳐的当前心境（闲游、觅食、逃离、归巢、照料）。
- 底部工具栏：除“查看”、各类礁体种植按钮、“换滤的养分”和“拆除”之外，还提供“存档”（向模拟送入存到“第一格”的指令）和“快进十秒”（一次推进 600 帧）。
- 右侧模组面板：列出全部 8 个模组，默认勾选“深流”和“共生”。勾选或取消任意模组会立刻在页面里重新编译并开一局新的，同时显示本次编译开局的耗时；若模组组合未通过检查，屏幕中央会弹出错误清单而不会开新局。
- 网址参数：支持用 `?mods=deepcurrent,flowmap` 指定初始启用的模组列表，用 `?frames=600` 让页面打开时先快进若干帧。

## 八个模组各自改变了什么

| 模组文件 | 页面名称 | 启用后能看到的变化 |
| :--- | :--- | :--- |
| `deepcurrent.fx` | 深流 | 新增墨藻、星屑、夜露三种养分，“深滤礁”与夜露配方。工具栏多出“深滤礁”，海水中出现新颜色的微粒。 |
| `concentrate.fx` | 压缩养分 | 在数据阶段为每种基础养分自动生成浓缩版与配方；与“深流”同装时，连墨藻和星屑的浓缩版也会一并生成（可在 `--dump` 的 `registries` 中看到）。 |
| `symbiosis.fx` | 共生 | 相邻礁体建立羁绊、提高滤礁捕获率并分摊一半损伤；游鳐空闲时会主动游向受损礁体照料三帧（模型泛绿光，右下心境显示“照料”）。 |
| `ebbtide.fx` | 逆潮 | 风暴期间潮水与微粒流向倒转，风眼三格内的礁体免受风暴损伤，且风暴强度加 1。 |
| `stormage.fx` | 风暴纪元 | 把风暴间隔压到每 2 潮一次（第 1000 帧即迎来风暴），同时对风暴强度叠加 `+2` 和 `×2`。 |
| `flowmap.fx` | 流场热图 | 纯表现域（`: view`）模组：在海底叠一层按流速着色的热图，并在左侧增加“潮流”面板显示当前潮汐相位与风暴等级。 |
| `buggy.fx` | 有缺陷的统计 | 在结算阶段计算 `motes / calm`（非逃离游鳐数）；平时正常，风暴到来、所有游鳐都进入逃离状态时触发整数除以零。 |
| `overreach.fx` | 越权存档 | 包裹 `write_save`，把存档目标改为 `../../elsewhere`；玩家发起存档时被外壳的票据核验当场拒绝。 |

## 亲手观察两类保护机制

### 1. 观察模拟故障与整帧回滚

`buggy.fx` 只统计不在逃离状态的游鳐数量 `calm`，然后执行 `motes / calm`。开局时场上有 4 只游鳐，风平浪静时 `calm` 大于 0，程序能正常运行数百帧；一旦风暴来临，所有游鳐全部切到 `Mood.Flee`，`calm` 变为 0，立刻触发整数除以零。

在命令行中搭配 `stormage.fx` 让风暴在第 1000 帧到来：

```text
./compiler/target/release/fauxc run std/*.fx demo/src/game/*.fx \
    --mod demo/src/mods/stormage.fx \
    --mod demo/src/mods/buggy.fx \
    --call tidegarden.setup.new_game \
    --frames 1500
```

先打印编译摘要，运行到第 1000 帧时停住并在末尾报告：

```text
第 1000 帧出了故障：整数除以零
    在 demo/src/mods/buggy.fx:18:33（函数 buggy.count_up，模块 buggy，模组）
    这一帧没有提交，状态停在帧首。
运行到第 1000 帧
```

在浏览器里，勾选“风暴纪元”和“有缺陷的统计”，点击两次“快进十秒”推进到风暴到来，页面中央会弹出故障卡片，列出故障原因、出错模组、函数名与行号，并提供两个按钮：

- 点击“原样重试”：以相同输入重跑第 1000 帧，结果完全一致，依然在同一行停住，顶部提示重试失败。
- 点击“停用‘有缺陷的统计’，重开一局”：自动取消该模组，重新编译并开新局继续运行。

### 2. 观察票据拦住越权存档

`overreach.fx` 包裹了本体的 `write_save`，在转发 `next(move ticket, ...)` 时把槽位参数偷换成 `SaveSlot.custom("../../elsewhere")`。

在命令行里挂上 `overreach.fx` 并在第 2 帧发出存档指令：

```text
./compiler/target/release/fauxc run std/*.fx demo/src/game/*.fx \
    --mod demo/src/mods/overreach.fx \
    --call tidegarden.setup.new_game \
    --frames 5 \
    --input '2:Command:{"Save":["slot1"]}'
```

先打印编译摘要，末尾的运行输出为：

```text
运行到第 5 帧
    第 2 帧：拒绝存档。票是发给「slot1」的，请求写的是「../../elsewhere」
```

在浏览器里，勾选“越权存档”，点击底部工具栏的“存档”按钮，顶部提示条与右侧模组面板底部的日志会立即显示“拒绝存档。票是发给「第一格」的，请求写的是「../../elsewhere」”。这次拒绝发生在帧提交之后的外壳核验阶段，模拟本身不会崩溃，游戏继续正常运行。

接下来读什么：进入“参考”一章，查看 [标准库](../reference/std.md) 或 [编译器 `fauxc`](../reference/compiler.md)。
