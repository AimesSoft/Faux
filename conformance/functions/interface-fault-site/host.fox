module t : sim; use std.game.*
phase p
interface Iterator { type Item; fn next(self) -> Item }
impl Iterator for bool { type Item = i32; fn next(self) -> Item { 7 } }
fn fail<T>(unused: T) -> i32 { let zero = 0; 1 / zero }
fn relay<T: Iterator>(item: T) -> i32 { fail(item.next()) }
system s in p { relay(true) }
