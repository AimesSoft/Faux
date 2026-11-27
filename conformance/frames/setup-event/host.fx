module t : sim
phase p
event Ping { n: i32 }
fn begin() { emit Ping { n: 5 } }
