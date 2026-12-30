module t : sim; use std.game.*
phase p

enum Shape { square(i32), dot, circle }
struct Out { words: [Text], shapes: [Shape], pairs: Set<(i32, bool)>, told: [bool], left: Set<Text> }
var out: Out = default
system s in p {
    var words: Set<Text> = Set()
    out.told.push(words.insert("ice")); out.told.push(words.insert("fire")); out.told.push(words.insert("ice"))
    words.insert("a")
    for w in words {
        out.words.push(w)
        if w == "a" { words.insert("aa"); words.remove("ice") }
    }
    out.left = move words
    var shapes: Set<Shape> = Set()
    shapes.insert(Shape.circle); shapes.insert(Shape.square(3)); shapes.insert(Shape.dot); shapes.insert(Shape.square(-3))
    for x in shapes { out.shapes.push(x) }
    out.told.push(shapes.has(Shape.square(3))); out.told.push(shapes.remove(Shape.dot)); out.told.push(shapes.remove(Shape.dot))
    out.pairs.insert((1, true)); out.pairs.insert((1, false)); out.pairs.insert((-1, true)); out.pairs.insert((1, true))
}
