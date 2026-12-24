module m : sim
use t.*
patch combo on Moves.jab {
    map(move_) { var m = move_; m.damage += 5; m.next = Moves.hook; m.power = twice; m }
}
fn twice(x: i32) -> i32 { x * 2 }
