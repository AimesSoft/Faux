module bench : sim
phase update
resource out { turn:i32, total:i32, partial:i32, pending:bool }
fn seed() -> i32 { world.out.turn % 17 + 1 }
fn finish(value:i32) {
    world.out.total = (world.out.total + value) % 1000003
    world.out.turn += 1
}
