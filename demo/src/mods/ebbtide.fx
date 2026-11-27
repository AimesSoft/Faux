// 逆潮：风暴期间潮水倒流，风暴中心的礁体不受损。
// 用到：包裹一个表达式、可交换修改、可能不进入下游的边界包裹。
module ebbtide : sim
use tidegarden.data.*
use tidegarden.model.*
use tidegarden.currents.advance_tide
use tidegarden.weather.damage

/// 风暴期间流向反过来。
patch reverse_flow on advance_tide at expr #flow {
    map(flow) {
        if world.storm.level > 0 { Flow { dx: -flow.dx, dy: -flow.dy } } else { flow }
    }
}

patch stronger on storm_strength at expr #strength {
    add 1
}

const eye: Cell = Cell { x: 16, y: 16 }

/// 风眼三格之内不受损。这一条不一定进入下游，所以它和"共生"的 share_damage 谁在外层，结果不同：
/// 它在外，风眼里的礁体既不受损也不分担；它在内，风眼里的礁体仍会把一半损伤分给邻居。
patch calm_eye on damage {
    around(target, amount) {
        if let reef = target[Reef]?, distance(reef.cell, eye) <= 3 { return }
        next(target, amount)
    }
}
