# 世界、实体与组件

本页介绍游戏模拟状态的三类基本组织方式——实体（`Entity`）、组件（`component`）与全局资源（`resource`），以及 `world` 的访问与可见性规则。

## 组件与资源

挂在个体上的数据用 `component` 声明，整个世界唯一的一份数据用 `resource` 声明：

```fx
module game.world_ex : sim

component Position { x: i32, y: i32 }
component Health { hp: i32 }
component Shield { amount: i32 }

resource clock { tick: i32 }
resource score { total: i32 }
```

## 访问 `world`

在任意模拟域（`sim`）函数里都可以直接访问当前会话的世界 `world`，不需要作为参数层层传递。全局资源通过 `world.资源名` 读写，常配合 `alias` 简化路径：

```fx
phase logic

system advance_clock in logic {
    alias clock = world.clock
    clock.tick += 1
}
```

`world` 是不可复制、不可逃逸的会话访问权。在表现域（`view`）里同样可以直接读 `world`，但它指向的是上一帧已提交的只读模拟快照（见 [模拟域与表现域](sim-and-view.md)）。

## 生成、销毁与增删组件

用 `spawn(...)` 创建一个带初始组件的实体并返回它的 `Entity` 句柄，用 `id.add(...)` 追加组件，用 `destroy(id)` 销毁实体：

```fx
fn spawn_hero(x: i32, y: i32, with_shield: bool) -> Entity {
    let id = spawn(
        Position { x: x, y: y },
        Health { hp: 100 },
    )
    if with_shield {
        id.add(Shield { amount: 25 })
    }
    id
}

fn hurt(id: Entity, amount: i32) {
    guard alias health = id[Health]? else { return }
    health.hp = max(0, health.hp - amount)
    if health.hp == 0 {
        destroy(id)
    }
}
```

实体在生成那一刻就获得唯一且不可变的逻辑出生身份（由帧号、执行段身份与段内生成序号组成），不会暴露底层物理槽号，也不在段末改号。比较、排序、作为 Map 键、写入事件或写入存档时使用的都是同一个身份；实体销毁后，即使底层物理存储复用了槽位，旧句柄也不会复活。

按句柄访问组件时，用 `id[Health]?` 读取副本，用 `alias health = id[Health]?` 取得可写位置（见 [位置与别名](../tour/places.md)）。

## 段内立即自见

在同一个执行段（一个系统或任务从启动到返回或挂起）内，`spawn`、`destroy`、组件增删和字段修改立即对本段后续代码生效：刚生成的实体立刻可以按句柄读取或被新开的查询找到，刚销毁的实体立刻进入逻辑死亡状态。

接下来读什么：[查询](queries.md)。
