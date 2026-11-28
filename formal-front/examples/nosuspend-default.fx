module example : sim
fn pause() -> i32 { yield; 1 }
fn choose(value: i32 = pause()) -> i32 { value }
fn explicit() -> i32 nosuspend { choose(2) }
fn implicit() -> i32 nosuspend { choose() }
