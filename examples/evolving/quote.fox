module quote : sim

private const unit: i32 = 1
private fn adjust(n: i32) -> i32 { n + unit }

fn total(n: i32) -> i32 { adjust(n) }
fn rule() -> escaping fn(i32) -> i32 { adjust }
