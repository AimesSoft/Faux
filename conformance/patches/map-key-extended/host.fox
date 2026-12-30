module t : sim; use std.game.*
phase p
enum Element { fire, ice }
struct Spot { x: i32 }
struct Out { power: OrderedMap<Element, i32>, spots: OrderedMap<Spot, i32>, seen: Set<Element>, order: [Element] }
var out: Out = default
fn fill() {
    out.power[Element.ice] = 1; out.power[Element.fire] = 2
    out.spots[Spot { x: 2 }] = 1; out.spots[Spot { x: 1 }] = 2
    out.seen.insert(Element.ice)
}
system s in p {
    fill()
    for (e, n) in out.power { n += 10; out.order.push(e) }
    for e in out.seen { out.order.push(e) }
}
