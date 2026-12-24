module t : sim; use std.game.*
phase p
enum Shape { Dot, Ring(i32), Box(i32, i32) }
struct OutState { seen: [i32] = [] }; var out: OutState = default
fn read(s: Shape) -> i32 {
    var sum = 0
    if let Shape.Ring(r) = s { sum += r }
    if let Shape.Box(3, h) = s, h > 2 { sum += h * 10 } else { if let Shape.Box(_, _) = s { sum += 1 } }
    if let Shape.Dot = s { sum += 100 }
    sum
}
system s in p {
    out.seen.clear()
    for shape in [Shape.Dot, Shape.Ring(7), Shape.Box(3, 5), Shape.Box(3, 1), Shape.Box(2, 9)] { out.seen.push(read(shape)) }
}
