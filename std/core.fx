// 所有模块自动引入的基础函数。它们由运行时提供，这里只有声明。
module std.core : any

// 按类型选定一个静态容器，再以接收者作键。
interface TypeIndex<T> {
    type Store: Index<Self>
    alias store: Store
}

extern fn abs<T>(x: T) -> T
extern fn min<T>(a: T, b: T) -> T
extern fn max<T>(a: T, b: T) -> T
extern fn clamp<T>(x: T, low: T, high: T) -> T

extern fn floor(x: fix) -> fix
/// 以"圈"为单位的正弦和余弦：1.0 是一整圈。模拟域里它们的结果在所有平台上逐位相同。
extern fn sin_turns(turns: fix) -> fix
extern fn cos_turns(turns: fix) -> fix

extern fn format<T>(value: T, digits: i32 = 0) -> Text
/// 以 Unicode 标量值计数；不会将中文或四字节字符拆成字节。
extern fn text_len(text: Text) -> i32
/// 返回至多 count 个标量值组成的前缀，负数按零处理。
extern fn text_take(text: Text, count: i32) -> Text
/// 跳过开头至多 count 个 Unicode 标量值，负数按零处理。
extern fn text_drop(text: Text, count: i32) -> Text
/// 匹配连续子串，区分大小写。空串总是命中。
extern fn text_contains(text: Text, part: Text) -> bool
extern fn print(line: Text)

extern fn Array.len<T>(self: ref [T]) -> i32
extern fn Array.first<T>(self: ref [T]) -> T?
extern fn Array.push<T>(self: inout [T], item: T)
extern fn Array.pop<T>(self: inout [T]) -> T?
extern fn Array.clear<T>(self: inout [T])
extern fn Array.contains<T>(self: ref [T], item: T) -> bool

extern fn Map.has<K, V>(self: ref Map<K, V>, key: K) -> bool
extern fn Map.remove<K, V>(self: inout Map<K, V>, key: K) -> V?
extern fn Map.len<K, V>(self: ref Map<K, V>) -> i32
extern fn OrderedMap.has<K, V>(self: ref OrderedMap<K, V>, key: K) -> bool
extern fn OrderedMap.remove<K, V>(self: inout OrderedMap<K, V>, key: K) -> V?
extern fn OrderedMap.len<K, V>(self: ref OrderedMap<K, V>) -> i32

extern fn Set.insert<T>(self: inout Set<T>, item: T) -> bool
extern fn Set.remove<T>(self: inout Set<T>, item: T) -> bool
extern fn Set.has<T>(self: ref Set<T>, item: T) -> bool
extern fn Set.len<T>(self: ref Set<T>) -> i32
