module t : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}
phase p
struct OutState { n:i32 }; var out: OutState = default
system s in p {
let slot = SaveSlot.custom("bag")
with ticket = shell.save_ticket(slot) {
shell.write_save(move ticket, slot, snapshot())
shell.write_save(move ticket, slot, snapshot())
}
}
