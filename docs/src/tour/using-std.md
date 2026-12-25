# 用标准库写小程序

读完前面的语言基础后，可以用 `std/` 里的模块直接写出能运行的程序。`std.core` 自动生效，其他模块在文件开头写 `use std.<模块名>.*` 就能使用，`fauxc` 会按 `use` 自动补齐用到的标准库文件，命令行不必手列 `std/` 下的路径。

本页通过两个独立的小程序演示如何组合多个标准库模块，然后不改动程序本身，用模组直接改写标准库里的函数。各模块的常用函数签名见 [标准库](../reference/std.md)。

## 冒险小队花名册

下面的程序把 `std.names`、`std.random`、`std.stats`、`std.text` 和 `std.canvas` 拼在一起，为四名队员生成姓名和故乡，用 `4d6k3`（掷四个六面骰取较大的三个）掷出体魄与敏捷，统计全队均分与标准差，并用字符进度条排成对齐的表格。把它保存为 `roster.fx`：

```fx
module roster : any
use std.canvas.*
use std.names.*
use std.random.*
use std.stats.*
use std.text.*

fn main() {
    var r = rng(42)
    guard let stat_dice = dice("4d6k3") else { return }
    let members = elven().many(&r, 4)
    let homes = chinese_place().many(&r, 4)

    var rows = [["姓名", "故乡", "体魄", "敏捷", "总评"]]
    var team = tally()
    for i in 0..4 {
        let body = r.roll(stat_dice)
        let agile = r.roll(stat_dice)
        let avg = fix(body + agile) * 0.5
        team.add(avg)
        rows.push([
            members[i],
            homes[i],
            format(body).pad_left(2),
            format(agile).pad_left(2),
            bar(avg / 18.0, 10),
        ])
    }
    for line in table(&rows) { print(line) }
    print("全队均分 " + format(team.mean, 2) + "，标准差 " + format(team.deviation(), 2))
}
```

这里有几点值得留意：

- 模块声明在 `: any` 域，不涉及模拟帧，用 `--call roster.main --frames 0` 就能直接运行一次。
- `rng(42)` 返回的 `Rng` 是普通值，传给 `many(&r, 4)` 和 `r.roll(...)` 会推进同一条确定性随机流。
- `table(&rows)` 按中英文等宽显示宽度对齐列宽，汉字算两格，英文与数字算一格。

直接运行：

```sh
fauxc run roster.fx --call roster.main --frames 0
```

省略前面的编译摘要与末尾的 `null` 和帧号，程序打印出：

```text
姓名     │ 故乡   │ 体魄 │ 敏捷 │ 总评
─────────┼────────┼──────┼──────┼───────────
Thalas   │ 鹤洲   │ 11   │ 14   │ ███████░░░
Elaewyn  │ 松渡   │ 10   │ 13   │ ██████░░░░
Melalas  │ 青霞洲 │ 13   │ 10   │ ██████░░░░
Nimrilas │ 石洲   │ 10   │ 14   │ ███████░░░
全队均分 11.88，标准差 0.41
```

## 洞穴视野与找路

第二个程序组合 `std.worldgen`、`std.grid`、`std.list`、`std.path` 和 `std.canvas`。它先用细胞自动机挖出一座洞穴并只保留最大的一片连通空地，再挑出入口 `@` 和距入口最远的深处 `$`，用 `find_path` 标出最短路线 `·`，同时用 `sight` 算出入口火把能照亮的格子 `.`。保存为 `torch.fx`：

```fx
module torch : any
use std.canvas.*
use std.grid.*
use std.list.*
use std.path.*
use std.worldgen.*

fn main() {
    let area = Area { w: 46, h: 14 }
    let rough = cave(2026, area, 0.45)
    let open = keep_largest(area, &rough)
    guard let door = open.find(fn(free: bool) { free }) else { return }

    let steps = flood(area, &open, door)
    guard let goal = steps.best(fn(count: i32) { count }) else { return }
    let cost = open.map(fn(free: bool) { if free { 1 } else { 0 } })
    let way = find_path(area, &cost, door, goal)
    let lit = sight(area, &open, door, 7)

    var pic = canvas(area.w, area.h)
    for i in 0..area.count() {
        let at = area.at(i)
        if not open[i] { pic.dot(at.x, at.y, "#") }
        else if lit[i] { pic.dot(at.x, at.y, ".") }
    }
    for i in way {
        let at = area.at(i)
        pic.dot(at.x, at.y, "·")
    }
    let start_at = area.at(door)
    let end_at = area.at(goal)
    pic.dot(start_at.x, start_at.y, "@")
    pic.dot(end_at.x, end_at.y, "$")
    pic.show()
    print("空地 " + format(open.count(fn(free: bool) { free })) + " 格，火把照亮 "
        + format(lit.count(fn(seen: bool) { seen })) + " 格，路长 " + format(way.len() - 1) + " 步")
}
```

地图数据就是普通的平铺数组 `[bool]`，`Area` 负责在二维坐标和一维下标之间换算，`std.worldgen`、`std.path` 和 `std.canvas` 之间不需要做任何格式转换。运行它：

```sh
fauxc run torch.fx --call torch.main --frames 0
```

程序输出：

```text
##############################################
####################@·.#######################
###################..···################# ####
##################.....·.#######  ###      ###
##################.....···#####           ####
#################........····            #####
################.....##...  ·       ##  ######
############### ....####.   ·       ##########
###############   ..####    ·       ##########
###############     ####    ········  ########
###############      ##            ········###
################          ###  ##         $###
#####################    #########   ###  ####
##############################################
空地 197 格，火把照亮 66 格，路长 32 步
```

可以看到中央石柱在火把视野里投下了阴影，柱子后面的空地没有被 `.` 照亮。

## 用模组改写标准库

除运行时与外壳声明外，`std/` 里的模块本身就是普通的 Faux 源码，编译时作为本体的一部分参与织入。模组不需要程序预先留出配置接口，可以直接给标准库里的函数、方法和内部表达式打补丁（补丁的完整规则见 [补丁基础](../mods/patches.md) 与 [选择器与宿主变量](../mods/selectors.md)）。

### 修改返回值和方法结果

写一个模组 `harbor_guild.fx`，把 `std.names.chinese_place` 返回的地名后缀都换成海港风格，同时给 `std.random.Rng.roll` 兜底，让所有骰子结果不低于 `12`：

```fx
module harbor_guild : any
use std.names.*
use std.random.*

patch coastal_homes on chinese_place {
    map(style) { style with { ends: ["港", "屿"] } }
}

patch seasoned_rolls on Rng.roll {
    map(total) { max(total, 12) }
}
```

`roster.fx` 一个字也不用改，挂上 `--mod harbor_guild.fx` 重新运行：

```sh
fauxc run roster.fx --mod harbor_guild.fx --call roster.main --frames 0
```

输出结果变为：

```text
姓名     │ 故乡   │ 体魄 │ 敏捷 │ 总评
─────────┼────────┼──────┼──────┼───────────
Thalas   │ 鹤屿   │ 12   │ 14   │ ███████░░░
Elaewyn  │ 松港   │ 12   │ 13   │ ███████░░░
Melalas  │ 青霞屿 │ 13   │ 12   │ ███████░░░
Nimrilas │ 石屿   │ 12   │ 14   │ ███████░░░
全队均分 12.75，标准差 0.25
```

### 修改标准库函数内部的数字和参数

模组也可以伸进标准库函数体内部。`std.worldgen.smooth_cave` 中用 `space >= 5` 决定一格平滑后是空地还是岩壁。下面的模组 `bright_cavern.fx` 把这个字面量 `5` 减 `1`，让岩壁更容易塌开，同时用 `around` 包住 `std.path.sight`，把视野半径增加 `6`：

```fx
module bright_cavern : any
use std.path.*
use std.worldgen.*

patch wide_walls on smooth_cave at .. > lit 5 { add -1 }

patch brighter_torch on sight {
    around(area, clear, from, radius) {
        next(area, &clear, from, radius + 6)
    }
}
```

挂到 `torch.fx` 上运行：

```sh
fauxc run torch.fx --mod bright_cavern.fx --call torch.main --frames 0
```

输出变为：

```text
##############################################
##@···....#####             #        ##     ##
#....···...####                              #
#......···...#                               #
#........··········                          #
#..............   ·                         ##
#..............   ·                         ##
######.........   ·                         ##
#######.......    ·················         ##
####### .....                     ·         ##
####### .....                     ··········##
######## ... #                             $##
#########  #####                           ###
##############################################
空地 460 格，火把照亮 128 格，路长 51 步
```

洞穴变得宽阔得多，火把照亮的范围也随之扩大。

## 仓库里的更多例子

仓库的 `examples/` 目录下还有六个独立程序和三个模组，分别演示洞穴寻路、掷骰统计、噪声岛屿种树、起名学习、字符重写植物与体素射线瞭望，旁边附带真实运行输出。按同样的方式就能直接运行，例如：

```sh
fauxc run examples/island.fx --call island.main --frames 0
fauxc run examples/island.fx --mod examples/mods/high_tide.fx --call island.main --frames 0
```

接下来读什么：进入“写游戏”一章，从 [游戏框架、实体与组件](../game/world-and-entities.md) 开始，或查阅 [标准库](../reference/std.md)。
