module sample : sim
phase p
resource out { a: [i32], b: [i32] }
system tick in p {
    world.out.a = [1, 2]
    var copied = world.out.a.clone()
    copied.push(3)
    world.out.b = move copied
}
