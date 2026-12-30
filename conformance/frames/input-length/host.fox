module t : sim; use std.game.*
phase p
struct In { small: u8, big: u64, arr: [i32; 2] }
struct OutState { small: u8, big: u64, arr: [i32; 2] }; var out: OutState = default
system s in p { for x in inputs::<In>() { out.small = x.small
out.big = x.big
out.arr = x.arr } }
