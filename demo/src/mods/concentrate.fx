// 压缩养分：为每一种基础养分生成一个"浓缩"版本和对应的配方。
// 装了深流就连它的养分一起处理，没装就只处理本体的。它不依赖深流的任何代码。
module concentrate : sim
use tidegarden.data.*

generate concentrates in content after optional deepcurrent.content {
    for (id, def) in Nutrients {
        guard def.value <= 2 else { continue }

        let dense = define Nutrients[id.name + "_dense"] = NutrientDef {
            name: "浓缩" + def.name
            value: def.value * 5
        }
        define Recipes[id.name + "_dense"] = Recipe { inputs: [(id, 4)], output: dense, amount: 1 }
    }
}
