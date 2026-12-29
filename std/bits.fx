// 逐位运算，以及定点数和它底下 64 位整数的互换。
module std.bits : any

/// 能逐位运算的类型，也就是全部整数。
interface Bits {}
impl Bits for i8 {}
impl Bits for i16 {}
impl Bits for i32 {}
impl Bits for i64 {}
impl Bits for u8 {}
impl Bits for u16 {}
impl Bits for u32 {}
impl Bits for u64 {}

/// 逐位与、或、异或。负数按二进制补码看，结果总在原类型的范围里：`bit_and(-1, 6)` 是 6。
extern fn bit_and<T: Bits>(a: T, b: T) -> T pure
extern fn bit_or<T: Bits>(a: T, b: T) -> T pure
extern fn bit_xor<T: Bits>(a: T, b: T) -> T pure

/// 定点数底下的整数，也就是它乘以 2 的 32 次方。
extern fn fix_to_bits(x: fix) -> i64 pure
/// `fix_to_bits` 的反面：每个 `i64` 都对应一个定点数。
extern fn fix_from_bits(bits: i64) -> fix pure
