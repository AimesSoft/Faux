module tidegarden.currents : sim
use std.game.*
use tidegarden.data.*
use tidegarden.model.*

const tide_speed: fix = 0.002
const inflow: i32 = 6

/// 一个周期内流速的涨落：涨潮快，退潮慢。
fn swell(phase: fix) -> fix {
    0.15 + 0.1 * sin_turns(phase)
}

system advance_tide in environment {
    alias tide = tidegarden.model.tide
    tide.phase += tide_speed
    if tide.phase >= 1.0 {
        tide.phase -= 1.0
        tide.cycle += 1
    }

    let speed = #speed (swell(tide.phase) + fix(storm.level) * 0.05)
    let flow = #flow Flow { dx: cos_turns(tide.phase) * speed, dy: sin_turns(tide.phase) * speed }
    for i in 0..cell_count {
        flow_field.flows[i] = flow
    }

    for (_, reef, deflector) in query2::<Reef, Deflector>() {
        flow_field.flows[index_of(reef.cell)] = deflector.flow
    }
}

system drift in environment after advance_tide {
    for (id, mote) in query1::<&Mote>() {
        let flow = flow_field.flows[index_of(cell_of(mote.at))]
        mote.at.x += flow.dx
        mote.at.y += flow.dy
        if not in_bounds(cell_of(mote.at)) {
            destroy(id)
        }
    }

    for _ in 0..inflow {
        spawn(Mote { kind: random_nutrient(), at: inlet() })
    }
}

/// 新的微粒从上游的那条边漂进来。
fn inlet() -> Position {
    let flow = flow_field.flows[0]
    let along = fix(roll(u32(side))) + 0.5
    let far = fix(side) - 0.5
    if abs(flow.dx) >= abs(flow.dy) {
        Position { x: if flow.dx > 0.0 { 0.5 } else { far }, y: along }
    } else {
        Position { x: along, y: if flow.dy > 0.0 { 0.5 } else { far } }
    }
}

/// 基础养分里随便取一种。只取价值不超过 2 的，合成品不会从海里漂来。
fn random_nutrient() -> Id<Nutrients> {
    var basic: [Id<Nutrients>] = []
    for (id, def) in Nutrients {
        if def.value <= 2 { basic.push(id) }
    }
    basic[roll(u32(basic.len()))]
}
