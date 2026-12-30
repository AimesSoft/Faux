module sensor : sim
use std.game.*

struct Reading { value: i32 }
impl Component for Reading {}
struct Marker { rank: i32 }
impl Component for Marker {}
struct Tag { notify: escaping fn(i32) -> i32 }
impl Component for Tag {}

fn create(n: i32) -> Entity {
    let id = spawn(Reading { value: n })
    id.add(Marker { rank: n + 1 })
    let notify: escaping fn(i32) -> i32 = fn(x: i32) { x + n }
    id.add(Tag { notify: notify })
    id
}
