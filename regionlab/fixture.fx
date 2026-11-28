module lab : sim
use tidegarden.model.*
use tidegarden.data.*
use tidegarden.rays.nearest_mote
use tidegarden.weather.shelter_at

resource settings { count: i32, kind: i32, shelter: i32, nearest: Entity? }

fn prepare() {
    let cell = Cell { x: 1, y: 1 }
    let point = Position { x: 1.0, y: 1.0 }
    if world.settings.kind == 2 {
        spawn(Reef { kind: Reefs.filter, cell: cell, durability: 100 },
              Store { stock: Map(), wanted: Nutrients.salt })
    }
    for index in 0..world.settings.count {
        if world.settings.kind <= 2 {
            spawn(Mote { kind: Nutrients.salt, at: point })
        } else if world.settings.kind == 3 {
            spawn(Reef { kind: Reefs.shelter, cell: cell, durability: 100 })
        } else if world.settings.kind == 4 {
            spawn(Reef { kind: Reefs.filter, cell: cell, durability: 100 },
                  Store { stock: Map(), wanted: Nutrients.salt })
        } else {
            spawn(Reef { kind: Reefs.deflector, cell: cell, durability: 100 },
                  Deflector { flow: Flow { dx: 0.0, dy: 0.2 } })
        }
    }
}

fn nearest() {
    world.settings.nearest = nearest_mote(Position { x: 0.0, y: 0.0 }, 6)
}

fn shelter() { world.settings.shelter = shelter_at(Cell { x: 1, y: 1 }) }
