// 数组是值：复制、嵌套、借出、遍历中改动、放进枚举和可选值，各处互不影响。
module arrays : any

struct Part { at: fix, tags: [i32] }
struct Kit { name: Text, parts: [Part], spare: [i32] }
enum Load { Empty, Few(items: [i32]), One(part: Part) }

fn part(at: fix, n: i32) -> Part {
    var tags: [i32] = []
    for i in 0..n { tags.push(i * i) }
    Part { at: at, tags: move tags }
}
fn kit(n: i32) -> Kit {
    var parts: [Part] = []
    for i in 0..n { parts.push(part(fix(i), i)) }
    Kit { name: "kit", parts: move parts, spare: [7, 8, 9] }
}
fn total(xs: ref [i32]) -> i32 {
    var sum = 0
    for x in xs { sum += x }
    sum
}
fn weight(kit: ref Kit) -> i32 {
    var sum = 0
    for p in kit.parts { sum += p.tags.len() + total(&p.tags) }
    sum + total(&kit.spare)
}
/// 大到不会被展开的一段：反复分配再丢弃。
fn churn(n: i32) -> i32 {
    var sum = 0
    for i in 0..n {
        var rows: [[i32]] = []
        for j in 0..8 {
            var row: [i32] = []
            for k in 0..j + 1 { row.push(i + j * k) }
            rows.push(move row)
        }
        rows[3][1] += 100
        rows[3].push(5)
        let last = rows[7].len()
        rows.pop()
        sum += total(&rows[3]) + rows.len() + last
    }
    sum
}

fn copies() -> bool {
    var a = [[1, 2], [3], []]
    var b = a.clone()
    b[0].push(9)
    b[1][0] = 30
    b.push([4])
    a[2].push(5)
    let kept = a.clone()
    a.clear()
    a == [] and kept == [[1, 2], [3], [5]] and b == [[1, 2, 9], [30], [], [4]] and kept != b
}
fn nested_records() -> bool {
    var first = kit(5)
    var second = first
    second.parts[4].tags[2] = 40
    second.parts[1].tags.clear()
    second.spare.push(1)
    second.parts[0] = first.parts[4]
    second.parts[0].tags.pop()
    let before = weight(&first)
    first.parts[3].at = 9.5
    before == 24 + 10 + 20 and weight(&second) == 25 + (3 + 5) + (2 + 1) + (3 + 5) + (4 + 1 + 40 + 9) and
        second.parts[3].at == 3.0 and first.parts[3].at == 9.5 and first.name == second.name
}
fn grow(into: inout [i32], from: ref [i32]) {
    for x in from { into.push(x) }
}
fn apart() -> bool {
    var rows = [[1], [2, 3]]
    let extra = [5, 6, 7, 8]
    let (i, j) = (0, 1)
    grow(&rows[i], &extra)
    grow(&rows[j], &extra)
    var both = kit(2)
    let given = both.spare.clone()
    grow(&both.parts[1].tags, &given)
    rows == [[1, 5, 6, 7, 8], [2, 3, 5, 6, 7, 8]] and both.parts[1].tags == [0, 7, 8, 9] and both.spare == [7, 8, 9]
}
fn bump(p: inout Part) {
    p.at += 1.0
    p.tags.push(p.tags.len())
}
fn walking() -> bool {
    var xs = [1, 2, 3, 4, 5, 6]
    var seen: [i32] = []
    var i = 0
    while i < xs.len() {
        let x = xs[i]
        if x % 2 == 0 { xs.pop() }
        seen.push(x)
        i += 1
    }
    var ps = [part(1.0, 1), part(2.0, 2)]
    for i in 0..2 { bump(&ps[i]) }
    seen == [1, 2, 3, 4] and xs == [1, 2, 3, 4] and ps[1].at == 3.0 and ps[1].tags == [0, 1, 2] and ps[0].tags == [0, 1]
}
fn count(load: Load) -> i32 {
    match load {
        Load.Empty => 0,
        Load.Few(items) => items.len(),
        Load.One(p) => p.tags.len() * 100,
    }
}
fn payloads() -> bool {
    let loads = [Load.Empty, Load.Few([4, 5, 6]), Load.One(part(1.0, 3))]
    var sum = 0
    for l in loads { sum += count(l) }
    var maybe: [i32]? = none
    let was = maybe == none
    maybe = [1, 2]
    if let xs = maybe { sum += xs.len() * 1000 }
    let names = ["a", "b" + "c"]
    was and sum == 2303 and names.contains("bc") and not names.contains("c") and [[1], [2]].contains([2]) and
        ([1, 2, 3].first() ?? 0) == 1 and (names[1]? ?? "") == "bc" and names[2]? == none
}
fn same_source() -> bool {
    let shared = [1, 2, 3]
    var one = shared.clone()
    var two = shared.clone()
    one[0] = 10
    two[0] = 20
    one = two.clone()
    two[1] = 21
    shared == [1, 2, 3] and one == [20, 2, 3] and two == [20, 21, 3]
}

fn main() {
    if not copies() { print("copies") }
    if not nested_records() { print("nested_records") }
    if not apart() { print("apart") }
    if not walking() { print("walking") }
    if not payloads() { print("payloads") }
    if not same_source() { print("same_source") }
    print(format(churn(300)))
}
