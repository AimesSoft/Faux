module t : sim
use std.shell
use std.shell.{SaveSlot, SaveTicket}
phase p
resource out { n:i32 }
fn leak(slot:SaveSlot) -> SaveTicket { shell.save_ticket(slot) }
