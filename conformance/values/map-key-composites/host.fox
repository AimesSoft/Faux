module t : sim; use std.game.*
phase p

struct Pair { b: i32, a: Text }
enum Shape { square(i32), dot, circle(Text, i32) }
struct Out {
    tuples: OrderedMap<(Text, i32), i32>, records: OrderedMap<Pair, i32>, shapes: OrderedMap<Shape, i32>
    maybe: OrderedMap<i32?, i32>, lists: OrderedMap<[i32], i32>, who: OrderedMap<Entity, i32>, seen: [bool], sum: i32
}
var out: Out = default
system s in p {
    out.tuples[("b", 1)] = 1; out.tuples[("a", 9)] = 2; out.tuples[("a", -9)] = 3; out.tuples[("ab", 0)] = 4
    out.records[Pair { b: 2, a: "x" }] = 1; out.records[Pair { b: 1, a: "z" }] = 2; out.records[Pair { b: 2, a: "a" }] = 3
    out.shapes[Shape.circle("r", 1)] = 1; out.shapes[Shape.dot] = 2; out.shapes[Shape.square(7)] = 3; out.shapes[Shape.square(-7)] = 4
    out.maybe[none] = 1; out.maybe[-4] = 2; out.maybe[3] = 3
    out.lists[[2]] = 1; out.lists[[1, 5]] = 2; out.lists[[1]] = 3; out.lists[[]] = 4
    let first = spawn()
    let second = spawn()
    out.who[second] = 2; out.who[first] = 1
    let four: i32? = -4
    out.seen.push(out.tuples.has(("a", 9))); out.seen.push(out.records.has(Pair { b: 1, a: "x" }))
    out.seen.push(out.shapes.has(Shape.square(7))); out.seen.push(out.maybe.has(four)); out.seen.push(out.maybe.has(none))
    out.seen.push(out.lists.has([1])); out.seen.push(out.who.has(first))
    out.sum += out.shapes.remove(Shape.square(7)) ?? 0
    out.sum += out.records[Pair { b: 2, a: "a" }] * 10
    out.sum += out.maybe[four]? ?? 100
    out.sum += out.lists.remove([9]) ?? 1000
}
