module t : sim; use std.game.*
phase p
enum Shape { Dot, Ring(i32), Box(i32, i32) }
struct Bag { one: Shape = Shape.Ring(30), more: [Shape] = [Shape.Dot, Shape.Box(3, 4)] }
var bag: Bag = default
struct OutState { n: i32 }; var out: OutState = default
fn size(s: Shape) -> i32 { match s { Shape.Dot => { 0 }, Shape.Ring(r) => { r }, Shape.Box(w, h) => { w * h } } }
system s in p { out.n = size(bag.one) + size(bag.more[0]) + size(bag.more[1]) }
