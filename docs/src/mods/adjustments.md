# 可交换的数值修改

对同一数值依次加 5、乘 2，初值为 12 时得到 34。先乘 2、再加 5 则得到 29。用两个普通 `map` 补丁实现这两个操作，结果取决于补丁顺序。

`add`、`scale`、`at_least` 和 `at_most` 采用固定的合并规则。它们之间可以交换加载顺序。

## 示例

`batch.fox` 计算批处理所需的容量。

```fx
module batch : sim

const limit: i32 = 100

fn capacity(n: i32) -> i32 {
    #size (10 + n * 2)
}

fn main() -> i32 { capacity(1) }
```

扩展 `reserve.fox` 在计算结果上加 5。

```fx
module reserve : sim
use batch.capacity

patch spare on capacity at expr #size { add 5 }
```

扩展 `grow.fox` 在同一位置加 3 并将容量翻倍，另行限制常量 `limit` 的上限。

```fx
module grow : sim
use batch.{capacity, limit}

patch expand on capacity at expr #size {
    add 3
    scale 2
}

patch cap on limit { at_most 64 }
```

```sh
fauxc run batch.fox --mod reserve.fox --mod grow.fox --call batch.main --frames 0
fauxc run batch.fox --mod grow.fox --mod reserve.fox --call batch.main --frames 0
```

两次都返回 `40`，即 `(12 + 5 + 3) * 2`。两种顺序下 `limit` 都是 `64`。

## 合并规则

同一节点上的数值修改按以下步骤合并。

1. 加上所有 `add` 的和。
2. 乘以所有 `scale` 的积。
3. 应用所有 `at_least` 中最大的下限。
4. 应用所有 `at_most` 中最小的上限。

操作数必须是常量表达式。整数计算使用精确中间值，最后检查一次目标类型的范围。例如，给 `i8` 的最大值同时应用 `add 1` 和 `add -1`，合并后增量为零。

需要按运行期输入决定修改量时，可以用普通的 `map` 或 `around` 补丁。

下一节 [顺序与冲突](ordering-and-conflicts.md)
