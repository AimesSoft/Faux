module tidegarden.weather : sim
use tidegarden.data.*
use tidegarden.model.*

event Collapsed { reef: Entity, cell: Cell }
event StormBegan { level: i32 }
event StormEnded { }

/// 周围的庇礁为这一格提供的减免。
fn shelter_at(cell: Cell) -> i32 {
    var total = 0
    for (_, near) in query(Reef) {
        let def = Reefs[near.kind]
        if def.role == ReefRole.Shelter and distance(near.cell, cell) <= def.radius {
            total += def.power
        }
    }
    total
}

fn damage(target: Entity, amount: i32) {
    guard alias reef = target[Reef]? else { return }
    let net = #net max(0, amount - shelter_at(reef.cell))
    reef.durability -= net
    if reef.durability <= 0 {
        emit Collapsed { reef: target, cell: reef.cell }
        destroy(target)
    }
}

system storm_cycle in hazards {
    alias storm = world.storm
    if storm.remaining > 0 {
        storm.remaining -= 1
        if storm.remaining == 0 {
            storm.level = 0
            emit StormEnded { }
        }
        return
    }

    if world.tide.cycle >= (storm.count + 1) * storm_interval {
        storm.count += 1
        storm.level = storm_strength(storm.count)
        storm.remaining = 600
        emit StormBegan { level: storm.level }
    }
}

system batter in hazards after storm_cycle {
    let level = world.storm.level
    if level == 0 { return }
    // 风暴期间每 60 帧打一次。
    if world.storm.remaining % 60 != 0 { return }
    for (id, _) in query(Reef) {
        damage(id, level)
    }
}

/// 风平浪静的时候，礁体慢慢长回来。
system mend in hazards after batter {
    if world.storm.level > 0 { return }
    if u32(world.tide.phase * 1000.0) % 20 != 0 { return }
    for (_, reef) in query(&Reef) {
        reef.durability = min(Reefs[reef.kind].durability, reef.durability + 1)
    }
}
