module b : sim
use t.*
define Moves.kick = Move { damage: 50, next: Moves.jab, power: same }
patch triple on t.Moves.jab { map(entry) { var m = entry; m.damage *= 3; m.next = Moves.kick; m } }
patch swap on Moves.hook { around() { Move { damage: next().damage + 1, power: same } } }
