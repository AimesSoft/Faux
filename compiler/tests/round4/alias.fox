module t : sim; use std.game.*
phase p
struct OutState { a: [i32] }; var out: OutState = default
system s in p { out.a = [1]
alias old = out.a[0]
out.a = [2]
old = 9 }
