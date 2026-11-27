module t : sim
use std.shell
use std.shell.{SaveSlot, SaveTicket}
phase p
resource out { n:i32 }
system s in p {
let slot = SaveSlot.custom("bag")
with ticket = shell.save_ticket(slot) {
shell.write_save(move ticket, slot, world.snapshot())
shell.write_save(move ticket, slot, world.snapshot())
}
}
