# 游戏框架、实体与组件

本页说明游戏框架 `std.game` 与语言本身的分工、如何引入游戏框架，以及实体（`Entity`）、组件（`Component`）与模块状态的基本用法。

## 游戏框架是一个标准库：`std.game`

Faux 是一门通用语言，实体、组件、查询、阶段、系统与事件都不是语言内建语法，而是由标准库 `std.game` 提供的游戏框架。写游戏逻辑时，在模块开头显式引入它：

```fx
module game.world_ex : sim
use std.game.*
```

不引入 `std.game` 时，不能使用 `phase`、`system`、`Entity`、`Component`、`Event` 等游戏框架声明，这些名字在普通模块里只是一般标识符。

语言与游戏框架各自负责的边界如下：

| 层次 | 负责的内容 |
| :--- | :--- |
| 语言 | 值与类型、泛型与接口、模块级 `var` 状态根（含泛型状态）、位置与 `alias` / `&`、事务步与故障回滚、协程（`task` / `yield`）、数据阶段与注册表、声明形式（`form`）、类型下标（`TypeIndex`）、补丁与类型扩展、权限票据、计算域与外部声明 |
| 游戏框架（`std.game`）与标准运行器 | 实体句柄 `Entity` 及其出生、销毁和逻辑出生身份；组件与事件标记接口（`Component`、`Event`）；泛型组件表 `components<T>` 及其 `TypeIndex` 实现；`phase` 与 `system` 声明形式和按帧调度；实体查询（`query1`～`query4`、`pairs`）、输入读取（`inputs`）与事件投递（`emit`、`events`） |

## 组件与模块状态

在 `std.game` 中，组件就是一个实现空接口 `Component` 的普通结构体；整个会话共享的单份状态直接用语言自身的模块级 `var` 声明（见 [模块状态](../tour/module-state.md)）：

```fx
module game.world_ex : sim
use std.game.*

struct Position { x: i32, y: i32 }
impl Component for Position {}
struct Health { hp: i32 }
impl Component for Health {}
struct Shield { amount: i32 }
impl Component for Shield {}

struct ClockState { tick: i32 }
var clock: ClockState = default
var score: i32 = 0

phase logic

system advance_clock in logic {
    clock.tick += 1
}
```

模块状态按普通模块成员解析，直接写 `clock.tick` 即可读写（跨模块时通过 `use` 或全名访问）。在表现域（`view`）里同样可以直接读取这些模块状态与实体组件，但读到的是上一帧已提交的只读模拟快照（见 [模拟域与表现域](sim-and-view.md)）。

## 生成、销毁与增删组件

`std.game` 提供以下实体与组件操作：

- `spawn(...)`：创建一个带初始组件的实体并返回它的 `Entity` 句柄（无参数调用 `spawn()` 创建不带组件的空实体）。
- `id[Shield] = Shield { amount: 25 }`：安装或覆盖组件。`std.game` 为 `Entity` 实现了 `TypeIndex<T>`，把 `id[C]` 映射到泛型组件表 `components<C>[id]`，因此用下标赋值即完成安装或覆盖。
- `id[Health]` 与 `id[Health]?`：读取组件值或可选值；配合 `alias health = id[Health]?` 取得可写位置（见 [位置与别名](../tour/places.md)）。
- `id.has::<Shield>()`：检查实体当前是否装有 `Shield` 组件。
- `id.remove::<Shield>()`：从实体上移除 `Shield` 组件。
- `destroy(id)`：销毁实体。

```fx
fn spawn_hero(x: i32, y: i32, with_shield: bool) -> Entity {
    let id = spawn(
        Position { x: x, y: y },
        Health { hp: 100 },
    )
    if with_shield {
        id[Shield] = Shield { amount: 25 }
    }
    id
}

fn strip_shield(id: Entity) {
    if id.has::<Shield>() {
        id.remove::<Shield>()
    }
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

组件的别名失效沿用底层映射的安装序号规则：覆盖已装组件的值时，已有 `alias` 保持有效；把组件移除再重新安装会得到新的安装序号，旧 `alias` 永久失效，不会复活。

## 段内立即自见

在同一个执行段（一个系统或任务从启动到返回或挂起）内，`spawn`、`destroy`、组件增删与模块状态修改立即对本段后续代码生效：刚生成的实体立刻可以按句柄读取或被新开的查询找到，刚销毁的实体立刻进入逻辑死亡状态。

接下来读什么：[查询](queries.md)。
