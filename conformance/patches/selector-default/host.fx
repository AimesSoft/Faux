module t : sim
phase p
resource out { omitted: i32, explicit: i32 }
fn score(value: i32 = 3) -> i32 { value }
system s in p {
    world.out.omitted = score()
    world.out.explicit = score(3)
}
