module tidegarden.production : sim
use std.game.*
use tidegarden.data.*
use tidegarden.model.*

/// 离礁体越近的微粒越容易被吸住。返回十次里成功的次数。
fn catch_chance(kind: Id<Reefs>, dist: i32) -> i32 {
    max(0, Reefs[kind].power - dist * 2)
}

system absorb in production {
    for (_, reef, store) in query2::<Reef, &Store>() {
        let def = Reefs[reef.kind]
        guard def.role == ReefRole.Filter, let wanted = store.wanted else { continue }

        for (mote_id, mote) in query1::<Mote>() {
            guard mote.kind == wanted else { continue }
            let dist = distance(cell_of(mote.at), reef.cell)
            guard dist <= def.radius else { continue }

            if roll(10) < u32(catch_chance(reef.kind, dist)) {
                deposit(&store.stock, wanted, 1)
                destroy(mote_id)
            }
        }
    }
}

fn has_inputs(stock: ref Map<Id<Nutrients>, i32>, inputs: ref [(Id<Nutrients>, i32)]) -> bool {
    for (kind, count) in inputs {
        if (stock[kind]? ?? 0) < count { return false }
    }
    true
}

system refine in production after absorb {
    for (_, reef, store) in query2::<Reef, &Store>() {
        guard Reefs[reef.kind].role == ReefRole.Refine else { continue }

        for (_, recipe) in Recipes {
            guard has_inputs(&store.stock, &recipe.inputs) else { continue }
            for (kind, count) in recipe.inputs {
                withdraw(&store.stock, kind, count)
            }
            deposit(&store.stock, recipe.output, recipe.amount)
            economy.score += i64(Nutrients[recipe.output].value * recipe.amount)
            break
        }
    }
}

/// 让两个仓里每种养分的数量尽量接近。
fn balance(a: inout Map<Id<Nutrients>, i32>, b: inout Map<Id<Nutrients>, i32>) {
    for (kind, _) in Nutrients {
        let diff = (a[kind]? ?? 0) - (b[kind]? ?? 0)
        if diff >= 2 {
            withdraw(&a, kind, diff / 2)
            deposit(&b, kind, diff / 2)
        } else if diff <= -2 {
            withdraw(&b, kind, -diff / 2)
            deposit(&a, kind, -diff / 2)
        }
    }
}

system share in production after refine {
    for ((_, reef_a, store_a), (_, reef_b, store_b)) in pairs(query2::<Reef, &Store>()) {
        if distance(reef_a.cell, reef_b.cell) == 1 {
            balance(&store_a.stock, &store_b.stock)
        }
    }
}
