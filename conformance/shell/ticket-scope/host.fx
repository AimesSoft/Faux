module t : sim
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}
fn save() { let slot = SaveSlot.custom("bag")
 with ticket = shell.save_ticket(slot) {}
 shell.write_save(move ticket, slot, snapshot())
}
