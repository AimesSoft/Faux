module t : sim; use std.game.*
phase p
struct Spot { x: fix, y: fix }
struct Trail { at: Spot, age: i32, steps: [i32] }
enum Mode { Idle, Run(order: [i32]), Wait(left: i32) }
struct Batch { from: i32, items: [Spot] }; impl Event for Batch {}
struct FieldState { spots: [Spot], trails: [Trail], mode: Mode, picks: [i32] }
struct OutState { sum: i32, seen: i32, last: fix, order: i32, deep: i32, kept: i32 }
var field: FieldState = FieldState { spots: [], trails: [], mode: Mode.Idle, picks: [3, 1, 2] }
var out: OutState = OutState { sum: 0, seen: 0, last: 0.0, order: 0, deep: 0, kept: 0 }
fn moved(spots: ref [Spot], by: fix) -> [Spot] {
    var next: [Spot] = []
    for s in spots { next.push(Spot { x: s.x + by, y: s.y }) }
    move next
}
fn older(trails: ref [Trail]) -> [Trail] {
    var rest: [Trail] = []
    for t in trails {
        if t.age < 3 {
            var steps = t.steps.clone()
            steps.push(t.age)
            rest.push(Trail { at: t.at, age: t.age + 1, steps: move steps })
        }
    }
    move rest
}
system step in p {
    field.spots = moved(&field.spots, 0.5)
    field.spots.push(Spot { x: 0.0, y: 1.0 })
    field.trails = older(&field.trails)
    field.trails.push(Trail { at: field.spots[0], age: 0, steps: [9] })
    field.picks[1] += 10
    match field.mode {
        Mode.Idle => { field.mode = Mode.Run(field.picks.clone()) }
        Mode.Run(order) => { field.mode = Mode.Wait(order[1]) }
        Mode.Wait(left) => { field.mode = Mode.Idle; out.order = left }
    }
    emit(Batch { from: field.spots.len(), items: field.spots.clone() })
}
system gather in p after step {
    for b in events::<Batch>() {
        out.seen += b.items.len() + b.from
        out.last = b.items[0].x
    }
    var deep = 0
    for t in field.trails { for s in t.steps { deep = (deep * 10 + s) % 1000003 } }
    out.deep = deep
    out.kept = field.trails.len()
    var total = 0
    for i in 0..field.picks.len() { total += field.picks[i] }
    out.sum = total
}
