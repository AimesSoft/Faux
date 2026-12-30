# 扩展注册表

`registry` 声明一张有名字的表。`define` 在加载时登记条目。程序和扩展可以向同一张表写入条目。加载完成后，表只读。

## 声明与登记

将以下代码保存为 `formats.fox`。

```fx
module formats : sim

struct FileType { suffix: Text }
registry Formats: FileType

define Formats.txt = FileType { suffix: ".txt" }
define Formats.csv = FileType { suffix: ".csv" }

stage compress

fn main() -> i32 {
    var count = 0
    for (_, entry) in Formats {
        count += 1
    }
    count
}
```

`Formats.txt` 的类型是 `Id<Formats>`。用 `Formats[Formats.txt]` 读取对应的 `FileType`。遍历时，每一行包含条目标识和值。

扩展文件 `markup.fox` 增加一种文件格式。

```fx
module markup : sim
use formats.{Formats, FileType}

define Formats.md = FileType { suffix: ".md" }
```

```sh
fauxc run formats.fox --call formats.main --frames 0
fauxc run formats.fox --mod markup.fox --call formats.main --frames 0
```

两次调用分别返回 `2` 和 `3`。重复登记同名条目会导致加载失败。

## 批量生成

`stage` 声明数据阶段。`generate` 在指定阶段执行。以下扩展 `gzip.fox` 为每一种已登记的格式生成对应的压缩格式。

```fx
module gzip : sim
use formats.*

generate compressed in compress {
    for (id, entry) in Formats {
        define Formats[id.name + "_gz"] = FileType {
            suffix: entry.suffix + ".gz"
        }
    }
}
```

```sh
fauxc run formats.fox --mod markup.fox --mod gzip.fox --call formats.main --frames 0
```

顶层的 `define` 在具名数据阶段之前执行。`compressed` 因此能读到三个条目，生成另外三个，`main` 返回 `6`。

同一阶段的生成器默认看不到彼此写入的内容。用 `after` 指定依赖后，可以读取前驱及其前驱生成的条目。`after optional` 允许目标模块缺席。循环依赖会导致加载失败。

生成器不能读写运行期的模块状态。当前实现也不支持在数据阶段调用泛型函数。

下一节 [函数补丁](patches.md)
