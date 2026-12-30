// An explicit host protocol so that the test works without any optional library.
module std.shell : sim
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
extern fn SaveSlot.custom(path:Text)->SaveSlot
extern fn snapshot()->WorldSnapshot
extern fn save_ticket(slot:SaveSlot)->SaveTicket
extern fn write_save(ticket:own SaveTicket, slot:SaveSlot, state:WorldSnapshot)

var sequence:i32=0
transient var scratch:i32=42
fn archive(path:Text, divisor:i32)->i32 {
    sequence+=1
    let slot=SaveSlot.custom("daily")
    let first=snapshot()
    sequence+=10
    with ticket=save_ticket(slot) { write_save(move ticket,SaveSlot.custom(path),first) }
    sequence/divisor
}
task suspended() { yield; let _=archive("daily",1) }
