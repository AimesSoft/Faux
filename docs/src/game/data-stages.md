# 数据阶段

本页介绍如何在加载期用 `registry`、`stage`、`define` 与 `generate` 构造并冻结游戏的静态内容表（如物品、建筑、配方），让本体与模组在运行前协作生成全部游戏数据。

## 开放注册表与静态内容编号

游戏里的物品、道具、敌人、配方等静态定义声明为开放注册表（`registry`），在数据阶段（`stage`）通过 `define` 登记条目：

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

组织规则如下：

- 模块顶层的 `define` 自动归入游戏声明的第一个数据阶段（上面是 `content`）；要放到其他数据阶段时写在 `generate 名 in 阶段 { ... }` 里。
- `Items.apple` 的类型是 `Id<Items>`。数据阶段结束并冻结后，注册表按确定键序为全部条目分配稠密编号。与运行期可能销毁的 `Entity` 不同，`Id<T>` 在会话内始终有效，运行期直接用 `Items[id]` 查表；写入存档时按符号名重映射，增删模组不会导致编号错位。

## 生成器与因果可见性

需要根据已有注册表内容批量生成新条目时，使用 `generate`。下面的生成器遍历全部价格不超过 `10` 的物品，为每一种生成一个 5 个一捆的批发条目（如果安装了 `extra_food` 模组，则排在它之后一并处理它新增的物品）：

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

`define` 写在表达式位置时会返回刚登记条目的 `Id<T>`，方便紧接着在别处引用。`after 模块.阶段` 表示排在那个模块在该阶段的全部贡献之后。

数据阶段按有限依赖有向无环图（DAG）推进：

- 所有数据生成器以及针对条目和生成器的补丁，在数据阶段开始之前全部确定并织入完成；可以补丁别的模组的生成器，但不能根据执行结果回头改写已运行的代码。给条目打补丁（见 [补丁基础](../mods/patches.md)）后，所有生成器和运行期看到的都是改过的条目，运行期不花额外时间，编号不变。
- 同一命名阶段内，生成器只能读上一已发布阶段的快照，加上显式声明了 `after` 的前驱传递闭包产出，看不到自己刚登记的条目；没有因果边的同阶段生成器互相不可见，防止结果依赖偶然的加载顺序。同一个名字登记两次是错误。
- 条目和生成器的内容可以用普通代码计算：调用自己写的普通函数、循环、`match` 与各种数值运算都可以，结果与运行期一致；不能读写世界，目前也不能调用泛型函数。算得太久或调用嵌套太深会让本次加载失败。
- 数据阶段处于确定性受限环境：按声明身份读包内资源，没有任意操作系统文件读、时钟或目录枚举，并受加载期预算约束。任何错误都会拒绝本次加载，不发布半成品，也不替换当前会话。

接下来读什么：[模拟域与表现域](sim-and-view.md)。
