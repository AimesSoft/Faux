// 库常见的写法：改写调用者给的数组，没有被用上的高阶函数，把函数存进局部再调用，基本类型上的方法。
module generic : any

struct Pair { x: i32, y: i32 }

fn Array.swapped<T>(self: inout [T], i: i32, j: i32) {
    let kept = self[i]
    self[i] = self[j]
    self[j] = kept
}
fn Array.mapped<T, U>(self: ref [T], f: fn(T) -> U) -> [U] {
    var out: [U] = []
    for x in self { out.push(f(x)) }
    move out
}
fn add_all(total: inout i32, xs: ref [i32]) {
    for x in xs { total += x }
}
fn nested(total: inout i32) {
    let xs = [1, 2, 3]
    add_all(&total, &xs)
}
/// 整个程序里没有这种签名的函数值。
fn never_called(f: fn(Pair) -> Pair?) -> Pair? {
    f(Pair { x: 1, y: 2 })
}
fn Text.twice(self: Text) -> Text { self + self }
fn i32.double(self: i32) -> i32 { self * 2 }
fn fix.half(self: fix) -> fix { self / 2.0 }

fn main() {
    var xs = [3, 1, 2]
    xs.swapped(0, 2)
    var total = 10
    nested(&total)
    add_all(&total, &xs)
    let step = 5
    let ys = xs.mapped(fn(x: i32) { Pair { x: x * step, y: x.double() } })
    let half: fix = 3.0
    let ok = xs == [2, 1, 3] and total == 22 and ys[0] == Pair { x: 10, y: 4 } and "ab".twice() == "abab" and half.half() == 1.5
    if ok { print("全部通过") }
}
