module tidegarden.commands : sim
use std.game.*
use tidegarden.data.*
use tidegarden.model.*
use std.shell
use std.shell.{SaveSlot, SaveTicket, snapshot}

enum Command {
    Plant(Id<Reefs>, Cell)
    Remove(Entity)
    SetFilter(Entity, Id<Nutrients>)
    Save(SaveSlot)
}

struct CommandRejected { reason: Text }
impl Event for CommandRejected {}

fn occupied(cell: Cell) -> bool {
    for (_, reef) in query1::<Reef>() {
        if reef.cell == cell { return true }
    }
    false
}

fn plant(kind: Id<Reefs>, cell: Cell) {
    let def = Reefs[kind]
    guard in_bounds(cell), not occupied(cell) else {
        emit(CommandRejected { reason: "这一格不能种" })
        return
    }
    guard economy.nutrients >= def.cost else {
        emit(CommandRejected { reason: "养分不够" })
        return
    }

    economy.nutrients -= def.cost
    let id = spawn(
        Reef { kind: kind, cell: cell, durability: def.durability },
        Store { stock: Map(), wanted: none },
    )
    if def.role == ReefRole.Deflect {
        id[Deflector] = Deflector { flow: Flow { dx: 0.0, dy: 0.2 } }
    }
}

/// 拆掉的礁体退还一半造价，延迟一段时间到账。
fn remove(id: Entity) {
    guard let reef = id[Reef]? else { return }
    schedule(refund(Reefs[reef.kind].cost / 2), frames: 500)
    destroy(id)
}

action refund(amount: i32) {
    economy.nutrients += amount
}

system run_commands in input {
    for command in inputs::<Command>() {
        match command {
            Command.Plant(kind, cell) => plant(kind, cell)
            Command.Remove(id) => remove(id)
            Command.SetFilter(id, kind) => {
                if alias store = id[Store]? { store.wanted = kind }
            }
            Command.Save(slot) => request_save(slot)
        }
    }
}

/// 滤礁留在仓里不收走的数量。
const reserve: i32 = 4

/// 每帧把滤礁攒下的基础养分收进账上。
system harvest in settle {
    for (_, reef, store) in query2::<Reef, &Store>() {
        guard Reefs[reef.kind].role == ReefRole.Filter, let wanted = store.wanted else { continue }
        // 留下一点给相邻的礁体分用，多出来的才收走。
        let spare = (store.stock[wanted]? ?? 0) - reserve
        if spare > 0 {
            withdraw(&store.stock, wanted, spare)
            economy.nutrients += spare * Nutrients[wanted].value
        }
    }
}

/// 存档要用外壳发的票。票只能往下传，不能留着。
fn write_save(ticket: own SaveTicket, slot: SaveSlot) {
    shell.write_save(move ticket, slot, snapshot())
}

fn request_save(slot: SaveSlot) {
    with ticket = shell.save_ticket(slot) {
        write_save(move ticket, slot)
    }
}
