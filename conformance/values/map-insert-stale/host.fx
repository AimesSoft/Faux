module t : sim
phase p
resource out { n: i32 }
system s in p {
    var tables: Map<i32,Map<i32,i32>> = Map()
    let key = 1
    tables[key] = Map()
    alias old = tables[key]
    tables.remove(key)
    tables[key] = Map()
    world.out.n = 7
    old.insert(3, 2)
}
