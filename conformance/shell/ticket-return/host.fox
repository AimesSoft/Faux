module t : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket}
phase p
struct OutState { n:i32 }; var out: OutState = default
fn leak(slot:SaveSlot) -> SaveTicket { shell.save_ticket(slot) }
