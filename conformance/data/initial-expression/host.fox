module t : sim; use std.game.*; use std.list.*
phase p
const k: i32 = 3
const twice: i32 = k * 2
struct Start { n: i32 = next_of(k), label: Text = "n" + format(k) }
var start: Start = default
const base: [i32] = [k, 1, 2]
var scaled: [i32] = base.map(fn(x: i32) { x * 10 })
var costs: [i32] = sorted(4)
struct OutState { a: i32, b: i32, label: Text, sum: i32, first: i32, sorted: i32 }
var out: OutState = OutState { a: twice, b: double(k), label: "", sum: 0, first: base.first() ?? 0, sorted: 0 }

fn next_of(n: i32) -> i32 { n + 1 }
fn double(n: i32) -> i32 { n * 2 }
fn sorted(n: i32) -> [i32] {
    var all: [i32] = []
    for i in 0..n { all.push((n - i) * (n - i)) }
    all.sort()
    move all
}

system read in p {
    let made = Start { n: 1 }
    out.label = made.label
    for x in scaled { out.sum += x }
    out.sorted = costs[2]
}
