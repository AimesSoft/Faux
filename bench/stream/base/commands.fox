module stream.commands : sim
use std.game.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}
use stream.data.*
use stream.model.*

enum Command {
    Attach(key: i32, encoding: Id<Encodings>)
    Configure(id: Entity, encoding: Id<Encodings>)
    Save(SaveSlot)
    Remove(Entity)
}
struct CommandRejected { key: i32 }
impl Event for CommandRejected {}
const reserve: i32 = 4

fn attach(key: i32, encoding: Id<Encodings>) {
    for (_, channel) in query1::<Channel>() {
        if channel.key == key { emit(CommandRejected { key: key }); return }
    }
    let cost = Encodings[encoding].value
    if metrics.credit < cost + reserve { emit(CommandRejected { key: key }); return }
    metrics.credit -= cost
    spawn(Channel { key: key, encoding: encoding, value: 0, mode: Mode.Open })
}

fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, snapshot())
}
fn request_save(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        write_save(move ticket, slot)
    }
}

action refund(value: i32) { metrics.credit += value }

fn detach(id: Entity) {
    let value = Encodings[id[Channel].encoding].value
    destroy(id)
    schedule(refund(value), frames: 40)
}

system run_commands in accept {
    for command in inputs::<Command>() {
        match command {
            Command.Attach(key, encoding) => { attach(key, encoding) }
            Command.Configure(id, encoding) => { id[Channel].encoding = encoding }
            Command.Save(slot) => { request_save(slot) }
            Command.Remove(id) => { detach(id) }
        }
    }
}
