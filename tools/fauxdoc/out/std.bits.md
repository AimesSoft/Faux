# `std.bits`

执行域：`any`

## 目录

- [接口](#section-interface)
  - [`Bits`](#interface-bits)
- [接口实现](#section-impl)
  - [`impl Bits for i8`](#impl-bits-for-i8)
  - [`impl Bits for i16`](#impl-bits-for-i16)
  - [`impl Bits for i32`](#impl-bits-for-i32)
  - [`impl Bits for i64`](#impl-bits-for-i64)
  - [`impl Bits for u8`](#impl-bits-for-u8)
  - [`impl Bits for u16`](#impl-bits-for-u16)
  - [`impl Bits for u32`](#impl-bits-for-u32)
  - [`impl Bits for u64`](#impl-bits-for-u64)
- [函数](#section-fn)
  - [`bit_and`](#fn-bit_and)（`extern`）
  - [`bit_or`](#fn-bit_or)（`extern`）
  - [`bit_xor`](#fn-bit_xor)（`extern`）
  - [`fix_to_bits`](#fn-fix_to_bits)（`extern`）
  - [`fix_from_bits`](#fn-fix_from_bits)（`extern`）

<a id="section-interface"></a>
## 接口

<a id="interface-bits"></a>
### `interface` `Bits`

能逐位运算的类型，也就是全部整数。

```fx
interface Bits
```

#### 已有实现

- [`impl Bits for i16`](#impl-bits-for-i16)（目标类型：`i16`，本模块）
- [`impl Bits for i32`](#impl-bits-for-i32)（目标类型：`i32`，本模块）
- [`impl Bits for i64`](#impl-bits-for-i64)（目标类型：`i64`，本模块）
- [`impl Bits for i8`](#impl-bits-for-i8)（目标类型：`i8`，本模块）
- [`impl Bits for u16`](#impl-bits-for-u16)（目标类型：`u16`，本模块）
- [`impl Bits for u32`](#impl-bits-for-u32)（目标类型：`u32`，本模块）
- [`impl Bits for u64`](#impl-bits-for-u64)（目标类型：`u64`，本模块）
- [`impl Bits for u8`](#impl-bits-for-u8)（目标类型：`u8`，本模块）

<a id="section-impl"></a>
## 接口实现

<a id="impl-bits-for-i8"></a>
### `impl Bits for i8`

```fx
impl Bits for i8
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`i8`

<a id="impl-bits-for-i16"></a>
### `impl Bits for i16`

```fx
impl Bits for i16
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`i16`

<a id="impl-bits-for-i32"></a>
### `impl Bits for i32`

```fx
impl Bits for i32
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`i32`

<a id="impl-bits-for-i64"></a>
### `impl Bits for i64`

```fx
impl Bits for i64
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`i64`

<a id="impl-bits-for-u8"></a>
### `impl Bits for u8`

```fx
impl Bits for u8
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`u8`

<a id="impl-bits-for-u16"></a>
### `impl Bits for u16`

```fx
impl Bits for u16
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`u16`

<a id="impl-bits-for-u32"></a>
### `impl Bits for u32`

```fx
impl Bits for u32
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`u32`

<a id="impl-bits-for-u64"></a>
### `impl Bits for u64`

```fx
impl Bits for u64
```

- 接口：[`Bits`](#interface-bits)
- 目标类型：`u64`

<a id="section-fn"></a>
## 函数

<a id="fn-bit_and"></a>
### `extern fn` `bit_and`

逐位与、或、异或。负数按二进制补码看，结果总在原类型的范围里：`bit_and(-1, 6)` 是 6。

```fx
extern fn bit_and<T: Bits>(a: T, b: T) -> T pure
```

- 外部声明：`extern` · 泛型：`T`: [`Bits`](#interface-bits) · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `T` | — |
| `b` | 值 | `T` | — |

- 返回：`T`

<a id="fn-bit_or"></a>
### `extern fn` `bit_or`

```fx
extern fn bit_or<T: Bits>(a: T, b: T) -> T pure
```

- 外部声明：`extern` · 泛型：`T`: [`Bits`](#interface-bits) · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `T` | — |
| `b` | 值 | `T` | — |

- 返回：`T`

<a id="fn-bit_xor"></a>
### `extern fn` `bit_xor`

```fx
extern fn bit_xor<T: Bits>(a: T, b: T) -> T pure
```

- 外部声明：`extern` · 泛型：`T`: [`Bits`](#interface-bits) · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `T` | — |
| `b` | 值 | `T` | — |

- 返回：`T`

<a id="fn-fix_to_bits"></a>
### `extern fn` `fix_to_bits`

定点数底下的整数，也就是它乘以 2 的 32 次方。

```fx
extern fn fix_to_bits(x: fix) -> i64 pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`i64`

<a id="fn-fix_from_bits"></a>
### `extern fn` `fix_from_bits`

`fix_to_bits` 的反面：每个 `i64` 都对应一个定点数。

```fx
extern fn fix_from_bits(bits: i64) -> fix pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `bits` | 值 | `i64` | — |

- 返回：`fix`
