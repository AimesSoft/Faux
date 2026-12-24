// 共生：相邻的礁体互相扶持，游鳐会照料礁体。
// 用到：加字段、加枚举变体、函数体内包裹一次调用、函数边界包裹、给匹配加分支、注入挂起。
module symbiosis : sim
use std.game.*
use tidegarden.data.*
use tidegarden.model.*
use tidegarden.production.absorb
use tidegarden.weather.damage
use tidegarden.rays.{choose_mood, act}

extend Reef { bond: i32 = 0 }
extend Mood { Tend(Entity) else Mood.Idle }

fn neighbors(cell: Cell) -> [Entity] {
    var found: [Entity] = []
    for (id, reef) in query1::<Reef>() {
        if distance(reef.cell, cell) == 1 { found.push(id) }
    }
    move found
}

/// 每帧按邻居数量更新羁绊。
system bond_up in production before absorb {
    for (_, reef) in query1::<&Reef>() {
        reef.bond = neighbors(reef.cell).len()
    }
}

/// 相邻礁体越多，吸收越快。
patch neighborly on absorb at call catch_chance {
    around(kind, dist) -> i32 {
        next(kind, dist) + host.reef.bond
    }
}

/// 羁绊深的礁体把一半损伤分给一个邻居。
/// 分出去的损伤按名字调用 damage，所以它也会经过所有补丁，包括这一个。
patch share_damage on damage {
    around(target, amount) {
        guard amount > 1, let reef = target[Reef]?, reef.bond >= 3,
              let neighbor = neighbors(reef.cell).first()
        else { return next(target, amount) }

        let passed = amount / 2
        damage(neighbor, passed)
        next(target, amount - passed)
    }
}

fn hurt_reef_near(from: Position, range: i32) -> Entity? {
    for (id, reef) in query1::<Reef>() {
        if reef.durability < 100 and distance(reef.cell, cell_of(from)) <= range { return id }
    }
    none
}

/// 没事可做的游鳐去照料附近受损的礁体。
patch prefer_tending on choose_mood {
    map(mood) {
        if mood == Mood.Idle, let ray = host.id[Ray]?, let reef = hurt_reef_near(ray.at, 4) {
            Mood.Tend(reef)
        } else {
            mood
        }
    }
}

/// 照料要持续三帧。act 是个普通函数，原本不挂起；
/// 这里注入的挂起沿调用链传到调用它的任务 swim。
patch tending on act at match Mood {
    case Mood.Tend(target) {
        for _ in 0..3 {
            guard alias reef = target[Reef]? else { break }
            reef.durability = min(100, reef.durability + 1)
            yield #tending
        }
    }
}
