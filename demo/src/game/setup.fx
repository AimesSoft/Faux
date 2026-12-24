module tidegarden.setup : sim
use std.game.*
use tidegarden.data.*
use tidegarden.model.*
use tidegarden.commands.plant
use tidegarden.rays.release_ray

/// 开局：一笔启动养分，一座种好的小庭园，几只游鳐。由外壳在第一帧之前调用。
fn new_game() {
    rng.state = 20261127
    economy.nutrients = 400

    plant(Reefs.filter, Cell { x: 9, y: 9 })
    plant(Reefs.filter, Cell { x: 10, y: 9 })
    plant(Reefs.refinery, Cell { x: 10, y: 10 })
    plant(Reefs.filter, Cell { x: 20, y: 12 })
    plant(Reefs.filter, Cell { x: 21, y: 12 })
    plant(Reefs.refinery, Cell { x: 21, y: 13 })
    plant(Reefs.shelter, Cell { x: 20, y: 14 })
    plant(Reefs.filter, Cell { x: 14, y: 20 })
    plant(Reefs.filter, Cell { x: 15, y: 20 })
    plant(Reefs.shelter, Cell { x: 12, y: 12 })
    plant(Reefs.deflector, Cell { x: 6, y: 14 })
    plant(Reefs.deflector, Cell { x: 6, y: 15 })

    // 滤礁轮流选一种基础养分。
    var basic: [Id<Nutrients>] = []
    for (id, def) in Nutrients {
        if def.value <= 2 { basic.push(id) }
    }
    var turn: i32 = 0
    for (_, reef, store) in query2::<Reef, &Store>() {
        if Reefs[reef.kind].role == ReefRole.Filter {
            store.wanted = basic[turn % basic.len()]
            turn += 1
        }
    }

    release_ray(Cell { x: 8, y: 24 })
    release_ray(Cell { x: 16, y: 6 })
    release_ray(Cell { x: 25, y: 18 })
    release_ray(Cell { x: 5, y: 5 })
}
