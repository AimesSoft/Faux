module t : sim; use std.game.*
phase p
struct Move { damage: i32, next: Id<Moves>? = none, power: fn(i32) -> i32 }
fn same(x: i32) -> i32 { x }
registry Moves: Move
define Moves.jab = Move { damage: 10, power: same }
define Moves.hook = Move { damage: 20, next: Moves.jab, power: same }
stage extra
generate late in extra { define Moves["late"] = Move { damage: 5, power: same } }
struct OutState { jab: i32, hook: i32, chain: i32, count: i32 }; var out: OutState = default
system s in p {
    out.jab = Moves[Moves.jab].power(Moves[Moves.jab].damage)
    out.hook = Moves[Moves.hook].damage
    out.chain = if let next = Moves[Moves.jab].next { Moves[next].damage } else { -1 }
    out.count = 0
    for (_, _) in Moves { out.count += 1 }
}
