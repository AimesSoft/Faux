# 内建类型

本页介绍 Faux 的整数、溢出语义、定点数与浮点数、布尔、文本、元组以及可选类型。

## 整数与溢出检查

Faux 的整数一律显式写出符号与位宽，没有随平台字长变化的默认整型：

- 有符号整数：`i8`、`i16`、`i32`、`i64`
- 无符号整数：`u8`、`u16`、`u32`、`u64`

普通整数的算术运算默认带溢出检查：溢出和整数除零都会直接触发运行时故障，不会静默回绕出负数。这样能避免“类型合法但数值已经错乱”的数据继续污染程序状态。

需要回绕或饱和语义时（例如伪随机数生成器或计数器上限），使用包装类型 `Wrap<T>` 与 `Sat<T>`；它们不与普通整数静默混算，需要取回普通整数时访问 `.value`：

```fx
module demo.types : sim

struct RngState { state: Wrap<u64> }
var rng: RngState = default

fn next_rand(limit: u32) -> u32 {
    alias state = rng.state
    state = state * 6364136223846793005 + 1442695040888963407
    u32((state >> 33).value % u64(limit))
}
```

字面量的具体类型优先取自周围表达式的上下文，例如上面的 `6364136223846793005` 推导为 `Wrap<u64>`，`0.25` 在需要时推导为 `fix`。当上下文没有依据时，整数字面量默认为 `i32`；小数字面量在 `sim` 域默认为 `fix`，在 `view` 域默认为 `f32`，在 `any` 和 `gpu` 域则必须显式写出类型。

## 定点数与浮点数

- `fix`：32.32 定点数，适合采样间隔、换算比例这类既要小数又要跨平台逐位一致的计算。
- `f32`、`f64`：IEEE 浮点数。在模拟域（`sim`）中，浮点运算和三角函数按严格数值与软件数学库求值，NaN 统一化，浮点除零遵循 IEEE 规则而不触发整数式故障；在表现域（`view`）中允许宽松数值。

```fx
const sample_period: fix = 0.25

fn wave(turns: fix) -> fix {
    1.0 + 0.5 * sin_turns(turns)
}
```

不同数值类型之间通过显式转换函数互转，如 `i32(x)`、`u32(n)`、`fix(x)`、`f32(x)`。整数的逐位运算（`bit_and`、`bit_or`、`bit_xor`）以及 `fix` 与其底层 `i64` 的互换（`fix_to_bits`、`fix_from_bits`）由 `std.bits` 提供；取整除法、平方根、指数对数、插值与角度计算见 `std.math`（详见 [标准库](../reference/std.md)）。

## 布尔、文本与元组

- 布尔类型 `bool`，字面量 `true`、`false`，逻辑运算写作 `and`、`or`、`not`。比较运算符不能链式连写（不能写 `0 <= x < 32`）。
- 文本类型 `Text`，字面量用双引号包裹，支持 `\n`、`\t`、`\\`、`\"` 转义，可用 `+` 拼接，如 `"文件名 " + name`。引入 `std.text.*` 后，可以直接在文本上用点号调用按 Unicode 码点计数的常用方法，如 `codes()`、`len()`、`slice`、`find`、`split`、`replace`、`trim`、`upper`、`lower`、`width`、`pad_left`、`pad_right`、`to_int` 与 `to_fix`（以及数组上的 `join` 和 `text_from_codes`）。
- 元组写作 `(A, B)`，适合打包少量相关值（如坐标对、文件名与长度 `(Text, i32)` 或一次返回多个结果的函数）。

## 可选类型

Faux 没有 `null`。可能缺失的值写作 `T?`，空值写作 `none`。需要 `T?` 的地方可以直接给出 `T` 值（自动包装成有值的可选值），但这条规则只对值成立；传递位置（`&x` 给 `ref` / `inout` 参数）或移交所有权（`move x` 给 `own` 参数）时，类型必须完全一致。

在映射查找、类型下标等可能缺失的操作后加 `?` 会得到可选值，用 `??` 提供默认值，用 `!` 表示断言目标必然存在（缺失则触发故障）：

```fx
struct FileIndex { counts: Map<Text, i32>, latest: Text? }

fn add_count(counts: inout Map<Text, i32>, name: Text, count: i32) {
    counts[name] = (counts[name]? ?? 0) + count
}
```

如何用 `if let` 和 `guard let` 拆开可选值见 [控制流](control-flow.md)；可选值与故障的边界见 [故障与可选值](faults.md)。

下一节为[函数与传递方式](functions.md)。
