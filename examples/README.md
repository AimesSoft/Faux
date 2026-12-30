# Faux 示例

[`evolving/`](evolving/) 演示长连接服务和动态组件界面如何选择换版和重建时机。

[`checkout/`](checkout/) 包含一个调用点补丁及其版本兼容性测试。

本目录根部收录六个使用标准库编写的独立程序，`mods/` 下有三个直接给标准库函数打补丁的模组。这些标准库示例的实际运行输出保存在同名 `.txt` 文件中。

## 示范程序

| 文件 | 内容 | 主要用到的模块 |
| :--- | :--- | :--- |
| `cave.fox` | 生成洞穴、保留最大连通空地、找最远角落并画出最短路线 | `std.worldgen`、`std.grid`、`std.path`、`std.list`、`std.canvas` |
| `dice.fox` | 多次掷骰子画分布折线图、算均值与标准差，并演示抽签袋 | `std.random`、`std.stats`、`std.list`、`std.text`、`std.canvas` |
| `garden.fox` | 用字符重写和海龟作图画三株植物，再画一维 90 号元胞自动机 | `std.toys`、`std.vec`、`std.math`、`std.grid`、`std.text`、`std.canvas` |
| `island.fox` | 用分形噪声生成岛屿高度图，并在合适海拔上均匀种树 | `std.worldgen`、`std.grid`、`std.vec`、`std.canvas` |
| `lookout.fox` | 从体素世界的一角逐格投射视线，用灰度字符渲染地形与洞穴 | `std.voxel`、`std.noise`、`std.vec`、`std.grid`、`std.math`、`std.canvas` |
| `names.fox` | 用内置音节表起名，并从矿石样例学习规律生成新词后排成表格 | `std.names`、`std.random`、`std.text`、`std.canvas` |

## 模组示例

`mods/` 下的三个模组都不改动示范程序本身，而是直接修改标准库里的函数：

| 模组文件 | 搭配程序 | 修改的标准库目标与效果 |
| :--- | :--- | :--- |
| `mods/wide_caves.fox` | `cave.fox` | 将 `std.worldgen.smooth_cave` 中的阈值字面量 `5` 减 `1`，让洞穴更宽敞连通 |
| `mods/high_tide.fox` | `island.fox` | 用 `map` 把 `std.worldgen.island` 返回的高度整体降低 `0.2`，模拟海面上涨 |
| `mods/accent.fox` | `names.fox` | 改写 `std.names.elven` 与 `std.names.chinese_place` 返回的结尾音节，改变口音并把地名结尾统一为“港” |

## 运行方式

以下六个程序使用可选的展示库。用默认特性构建 `fauxc` 后，在仓库根目录执行下列命令，工具按 `use` 自动补齐内嵌的标准库模块。关闭默认特性时，可在命令行显式提供用到的可选模块，例如 `fauxc run std/canvas.fox examples/names.fox --call names.main --frames 0`。

```sh
fauxc run examples/cave.fox --call cave.main --frames 0
fauxc run examples/cave.fox --mod examples/mods/wide_caves.fox --call cave.main --frames 0

fauxc run examples/island.fox --call island.main --frames 0
fauxc run examples/island.fox --mod examples/mods/high_tide.fox --call island.main --frames 0

fauxc run examples/names.fox --call names.main --frames 0
fauxc run examples/names.fox --mod examples/mods/accent.fox --call names.main --frames 0

fauxc run examples/dice.fox --call dice.main --frames 0
fauxc run examples/garden.fox --call garden.main --frames 0
fauxc run examples/lookout.fox --call lookout.main --frames 0
```
