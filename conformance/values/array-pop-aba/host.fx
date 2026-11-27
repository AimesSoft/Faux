module t : sim
phase p
resource out { n: i32 }
system s in p {
    var items = [1, 2]
    alias prefix = items[0]
    alias old = items[1]
    items.pop()
    items.push(3)
    world.out.n = prefix + old
}
