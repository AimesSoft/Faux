# 用标准库写小程序

`std.core` 自动导入。其他模块在文件开头用 `use` 引入，`fauxc` 会加载它们的依赖。

## 读取一行数值

将下面的代码保存为 `samples.fox`。程序读取一行以逗号分隔的数据，忽略无法解析的字段，打印有效样本数和平均值。

```fx
module samples : any
use std.text.*
use std.stats.mean

fn main() {
    let bom = text_from_codes([65279])
    let line = bom + "10, 20, 30"
    var values: [fix] = []
    for field in line.split(",") {
        if let x = field.trim().to_fix() {
            values.push(x)
        }
    }
    print(format(values.len()) + " " + format(mean(&values), 2))
}
```

`std.text` 提供拆分、去除首尾空白和解析数字的方法。`to_fix()` 返回 `fix?`，解析失败时返回 `none`。`std.stats.mean` 接受数组的只读位置。

```sh
fauxc run samples.fox --call samples.main --frames 0
```

`print` 输出 `2 25.00`。第一项开头有字节顺序标记 U+FEFF，十进制码点为 65279。`trim()` 默认保留这个字符，所以第一项解析失败，参与计算的只有 20 和 30。

## 扩展标准库函数

`Text.trim` 调用 `std.text.is_blank` 判断首尾字符是否为空白。将以下扩展保存为 `trim_bom.fox`。

```fx
module trim_bom : any
use std.text.is_blank

patch accept_bom on is_blank {
    around(code) {
        code == 65279 or next(code)
    }
}
```

遇到 U+FEFF 时补丁返回 `true`，其余字符交给 `next(code)` 判断。

```sh
fauxc run samples.fox --mod trim_bom.fox --call samples.main --frames 0
```

这次 `print` 输出 `3 20.00`。补丁作用于本次装载的程序中所有对 `is_blank` 的调用，包括对字段末尾的检查。若只想处理输入行开头的标记，可以在拆分前检查并移除它。

参见[标准库](../reference/std.md)、[函数补丁](../mods/patches.md)与[选择器与宿主变量](../mods/selectors.md)。
