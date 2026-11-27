module t : sim
phase p
resource out { n: i32 }
fn keep(old: inout i32, live: inout i32) { live = 7 }
system s in p {
    var table: Map<i32,i32> = Map()
    let key = 1
    table[key] = 2
    alias old = table[key]
    table.remove(key)
    table[key] = 3
    keep(&old, &table[key])
    world.out.n = table[key]
}
