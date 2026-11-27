// 深流：纯内容包。只有数据阶段的声明，没有一行会在游戏运行时执行的代码。
module deepcurrent : sim
use tidegarden.data.*

define Nutrients.inkweed = NutrientDef { name: "墨藻", value: 2 }
define Nutrients.stardust = NutrientDef { name: "星屑", value: 2 }
define Nutrients.nightdew = NutrientDef { name: "夜露", value: 20 }

define Reefs.deep_filter = ReefDef { name: "深滤礁", role: ReefRole.Filter, cost: 30, radius: 4, power: 9, durability: 90 }

define Recipes.nightdew = Recipe {
    inputs: [(Nutrients.inkweed, 2), (Nutrients.stardust, 2)]
    output: Nutrients.nightdew
    amount: 1
}
