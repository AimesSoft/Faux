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

/// 成员的声明次序和名字次序相反。
struct Card { rank: i32, order: i32 }
struct Wide { rank: i64, order: i64 }
struct Real { rank: fix, order: fix }
fn put(into: inout [Card], from: ref [Card], at: i32) { into[at] = from[at] }
fn put_wide(into: inout [Wide], from: ref [Wide]) -> i64 {
    into[0] = from[0]
    let copy = from[0]
    copy.rank
}
fn put_real(into: inout [Real], from: ref [Real]) -> fix {
    let copy = from[0]
    into[0] = copy
    copy.rank
}
fn whole_records() -> bool {
    let deck = [Card { rank: 5, order: 6 }, Card { rank: 7, order: 8 }]
    var cards = [Card { rank: 3, order: 0 }, Card { rank: 1, order: 1 }]
    put(&cards, &deck, 1)
    var wides = [Wide { rank: 3, order: 0 }]
    let wide = [Wide { rank: 5, order: 6 }]
    var reals = [Real { rank: 3.0, order: 0.0 }]
    let real = [Real { rank: 5.5, order: 6.5 }]
    put_wide(&wides, &wide) == 5 and put_real(&reals, &real) == 5.5 and
        cards[1].rank == 7 and cards[1].order == 8 and wides[0].rank == 5 and reals[0].order == 6.5
}

enum Mood { Calm, Angry, Busy }
struct Guest { age: fix, mood: Mood }
fn Guest.noise(self: ref Guest) -> fix {
    if self.age > 90.0 { 0.0 } else { loudness(self.mood, self.age) }
}
fn loudness(mood: Mood, age: fix) -> fix {
    match mood { Mood.Calm => 1.0, Mood.Angry => age * 2.0, Mood.Busy => age / 2.0 }
}
fn pieces() -> [i32] { [4, 5, 6] }
fn guests() -> [Guest] { [Guest { age: 10.0, mood: Mood.Busy }, Guest { age: 10.0, mood: Mood.Angry }] }
fn temporaries() -> bool {
    var sum = 0
    for piece in pieces() { sum += piece }
    var noise: fix = 0.0
    for guest in guests() { noise += guest.noise() }
    sum == 15 and pieces()[1] == 5 and guests()[1].age == 10.0 and noise == 25.0
}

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
    if ok and whole_records() and temporaries() { print("全部通过") }
}
