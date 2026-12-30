module load : sim

fn stable(seed: i32, count: i32) -> i32 {
    var x = seed
    for i in 0..count { x = (3 * x + 5) % 32749 }
    x
}

fn kernel(seed: i32, count: i32) -> i32 { stable(seed, count) }

fn inner(seed: i32, hot: i32, total: i32) -> i32 {
    var x = seed
    for i in 0..hot { x = kernel(x, 1) }
    stable(x, total - hot)
}

fn outer(seed: i32, hot: i32, total: i32) -> i32 {
    var x = seed
    if hot > 0 { x = kernel(seed, hot) }
    stable(x, total - hot)
}

fn empty(seed: i32, trips: i32) -> i32 {
    var x = seed
    for i in 0..trips { x = kernel(x, 0) }
    x
}

fn sink(x: i32) -> i32 { (x + 28) % 32749 }
fn send(x: i32) -> i32 { sink(x) }
fn sink8(x: i32, a: i32, b: i32, c: i32, d: i32, e: i32, f: i32, g: i32) -> i32 {
    (x + a + b + c + d + e + f + g) % 32749
}
fn send8(x: i32, a: i32, b: i32, c: i32, d: i32, e: i32, f: i32, g: i32) -> i32 {
    sink8(x, a, b, c, d, e, f, g)
}

fn narrow(seed: i32, trips: i32) -> i32 {
    var x = seed
    for i in 0..trips { x = send(x) }
    x
}
fn wide(seed: i32, trips: i32) -> i32 {
    var x = seed
    for i in 0..trips { x = send8(x, 1, 2, 3, 4, 5, 6, 7) }
    x
}

fn leaf(n: i32) -> i32 { n + 1 }
fn middle(n: i32) -> i32 { leaf(n) * 2 }
fn left(n: i32) -> i32 { middle(n) + 1 }
fn right(n: i32) -> i32 { middle(n) - 1 }
fn tree(seed: i32, trips: i32) -> i32 {
    var x = seed
    for i in 0..trips { x = (left(x) + right(x)) % 32749 }
    x
}
