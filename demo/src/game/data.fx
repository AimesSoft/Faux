module tidegarden.data : sim

struct NutrientDef { name: Text, value: i32 }

enum ReefRole { Filter, Deflect, Refine, Shelter }

struct ReefDef {
    name: Text
    role: ReefRole
    cost: i32
    radius: i32
    power: i32
    durability: i32
}

struct Recipe {
    inputs: [(Id<Nutrients>, i32)]
    output: Id<Nutrients>
    amount: i32
}

registry Nutrients: NutrientDef
registry Reefs: ReefDef
registry Recipes: Recipe

stage content

define Nutrients.glowweed = NutrientDef { name: "萤藻", value: 1 }
define Nutrients.salt = NutrientDef { name: "盐晶", value: 1 }
define Nutrients.warmsand = NutrientDef { name: "暖砂", value: 2 }
define Nutrients.dew = NutrientDef { name: "辉露", value: 8 }

define Reefs.filter = ReefDef { name: "滤礁", role: ReefRole.Filter, cost: 10, radius: 2, power: 6, durability: 100 }
define Reefs.deflector = ReefDef { name: "导流礁", role: ReefRole.Deflect, cost: 6, radius: 1, power: 1, durability: 80 }
define Reefs.refinery = ReefDef { name: "炼礁", role: ReefRole.Refine, cost: 24, radius: 0, power: 1, durability: 120 }
define Reefs.shelter = ReefDef { name: "庇礁", role: ReefRole.Shelter, cost: 16, radius: 3, power: 2, durability: 200 }

define Recipes.dew = Recipe {
    inputs: [(Nutrients.glowweed, 2), (Nutrients.salt, 1)]
    output: Nutrients.dew
    amount: 1
}

/// 两次风暴之间隔几个潮汐周期。
const storm_interval: i32 = 4

/// 第 n 次风暴的强度。
fn storm_strength(nth: i32) -> i32 {
    #strength (2 + nth)
}
