module sensor : sim
use std.game.*

struct Reading { value: i32 }
impl Component for Reading {}
struct Label { rank: i32, weight: i32 = 9 }
impl Component for Label {}

struct Legacy { value: i32 }
fn scale(r: Legacy) -> Reading { Reading { value: r.value * 100 } }
fn fail(r: Legacy) -> Reading { Reading { value: 100 / (r.value - 5) } }

fn advance() {
    for (_, r) in query1::<&Reading>() { r.value += 1 }
    for (_, label) in query1::<&Label>() { label.rank += label.weight }
}
