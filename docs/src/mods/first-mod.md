# 第一个模组：纯内容包

本页通过两个纯内容模组介绍如何不改写任何运行期代码就扩展游戏内容，以及模组之间如何在数据阶段协作。

## 本体：声明注册表与基础内容

假设游戏本体在 `game.items` 中定义了物品与批量打包两个注册表，并登记了三种基础物品：

```fx
module game.items : sim

struct ItemDef {
    name: Text
    price: i32
}

struct BundleDef {
    item: Id<Items>
    count: i32
    price: i32
}

registry Items: ItemDef
registry Bundles: BundleDef

stage content

define Items.apple = ItemDef { name: "苹果", price: 4 }
define Items.bread = ItemDef { name: "面包", price: 6 }
define Items.elixir = ItemDef { name: "灵药", price: 50 }
```

## 只加内容的模组

如果只需要往游戏里加入新物品，不需要写函数或补丁，直接在模块顶层用 `define` 往本体声明好的注册表里登记即可：

```fx
module extra_food : sim
use game.items.*

define Items.cheese = ItemDef { name: "奶酪", price: 8 }
define Items.honey = ItemDef { name: "蜂蜜", price: 10 }
```

模块顶层的 `define` 自动归入游戏声明的第一个数据阶段（这里是 `content`）。加载期数据阶段结束后，这些条目与本体内容合并冻结成只读表，本体遍历 `Items` 的代码都会自动识别它们，运行期不会引入额外的解释代码。

## 基于别的模组产出再生成

模组常常需要批量加工场上已有的内容，例如“给每一种平价物品（价格不超过 10）生成 5 个一捆的批发条目”，并且装了其他内容包时自动覆盖它们新增的物品：

```fx
module bulk_pack : sim
use game.items.*

generate packs in content after optional extra_food.content {
    for (id, def) in Items {
        guard def.price <= 10 else { continue }
        define Bundles[id.name + "_pack"] = BundleDef {
            item: id
            count: 5
            price: def.price * 4
        }
    }
}
```

这里用到了三条数据阶段规则（详见 [数据阶段](../game/data-stages.md)）：

- `after optional extra_food.content` 里的 `extra_food.content` 指 `extra_food` 模块在 `content` 阶段的全部贡献。写了 `optional` 后，没装 `extra_food` 时忽略这条边，只处理本体的苹果和面包；同时装上 `extra_food` 时排在它后面，一并为奶酪和蜂蜜生成打包条目。
- 如果写成 `after extra_food.content`（不加 `optional`），则表示硬依赖：`extra_food` 缺席时加载直接报错。
- 生成器在同一阶段内只看见上一阶段快照加上显式前驱闭包的产出，看不见无关兄弟模组碰巧先跑完的结果。

`bulk_pack` 没有引用 `extra_food` 里任何具体条目的名字或源码，只通过共享的注册表结构完成了联动。

接下来读什么：[补丁基础](patches.md)。
