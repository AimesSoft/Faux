module t : sim
phase p
resource out { items: Map<i32, i32>, ordered: OrderedMap<i32, i32>, n: i32, hit: bool, duplicate: bool }
system s in p {
    world.out.hit = world.out.items.insert(1, 6)
    alias item = world.out.items[1]
    world.out.duplicate = world.out.items.insert(1, 9)
    let first = world.out.ordered.insert(1, 4)
    let second = world.out.ordered.insert(1, 9)
    world.out.n = if first and not second { item + world.out.ordered[1] } else { 0 }
}
