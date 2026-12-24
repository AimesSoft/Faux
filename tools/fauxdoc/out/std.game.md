# `std.game`

执行域：`sim`

## 目录

- [接口](#section-interface)
  - [`Component`](#interface-component)
  - [`Event`](#interface-event)
- [结构](#section-struct)
  - [`Entity`](#struct-entity)（`extern`）
  - [`Phase`](#struct-phase)
  - [`System`](#struct-system)
- [接口实现](#section-impl)
  - [`impl<T: Component> TypeIndex<T> for Entity`](#impl-typeindex-for-entity)
- [注册表](#section-registry)
  - [`Phases`](#registry-phases)
  - [`Systems`](#registry-systems)
- [模块状态](#section-var)
  - [`components`](#var-components)
- [函数](#section-fn)
  - [`spawn`](#fn-spawn)（`extern`）
  - [`destroy`](#fn-destroy)（`extern`）
  - [`emit`](#fn-emit)（`extern`）
  - [`events`](#fn-events)（`extern`）
  - [`inputs`](#fn-inputs)（`extern`）
  - [`query1`](#fn-query1)（`extern`）
  - [`query2`](#fn-query2)（`extern`）
  - [`query3`](#fn-query3)（`extern`）
  - [`query4`](#fn-query4)（`extern`）
  - [`pairs`](#fn-pairs)（`extern`）
- [声明形式](#section-form)
  - [`phase`](#form-phase)
  - [`system`](#form-system)

<a id="section-interface"></a>
## 接口

<a id="interface-component"></a>
### `interface` `Component`

```fx
interface Component
```

<a id="interface-event"></a>
### `interface` `Event`

```fx
interface Event
```

<a id="section-struct"></a>
## 结构

<a id="struct-entity"></a>
### `extern struct` `Entity`

- 实现接口：[`TypeIndex<T>`](#impl-typeindex-for-entity)

- 外部声明：`extern struct`

```fx
extern struct Entity
```

<a id="struct-phase"></a>
### `struct` `Phase`

```fx
struct Phase
```

#### 字段 `after`

- 类型：`[Id<`[`Phases`](#registry-phases)`>]`

```fx
after: [Id<Phases>]
```

#### 字段 `before`

- 类型：`[Id<`[`Phases`](#registry-phases)`>]`

```fx
before: [Id<Phases>]
```

<a id="struct-system"></a>
### `struct` `System`

```fx
struct System
```

#### 字段 `run`

- 类型：`sim fn()`

```fx
run: sim fn()
```

#### 字段 `phase`

- 类型：`Id<`[`Phases`](#registry-phases)`>`

```fx
phase: Id<Phases>
```

#### 字段 `after`

- 类型：`[Id<`[`Systems`](#registry-systems)`>]`

```fx
after: [Id<Systems>]
```

#### 字段 `before`

- 类型：`[Id<`[`Systems`](#registry-systems)`>]`

```fx
before: [Id<Systems>]
```

<a id="section-impl"></a>
## 接口实现

<a id="impl-typeindex-for-entity"></a>
### `impl<T: Component> TypeIndex<T> for Entity`

```fx
impl<T: Component> TypeIndex<T> for Entity
```

- 接口：[`TypeIndex`](std.core.md#interface-typeindex)
- 目标类型：[`Entity`](#struct-entity)
- 类型下标：`T`
- 泛型：`T`: [`Component`](#interface-component)

#### 关联类型绑定

- `type Store` = `Map<`[`Entity`](#struct-entity)`, T>`

#### 关联位置

- `alias store = components<T>`

<a id="section-registry"></a>
## 注册表

<a id="registry-phases"></a>
### `registry` `Phases`

- 条目类型：[`Phase`](#struct-phase)

```fx
registry Phases: Phase
```

<a id="registry-systems"></a>
### `registry` `Systems`

- 条目类型：[`System`](#struct-system)

```fx
registry Systems: System
```

<a id="section-var"></a>
## 模块状态

<a id="var-components"></a>
### `var` `components`

- 类型：`Map<`[`Entity`](#struct-entity)`, T>` · 泛型：`T`: [`Component`](#interface-component)（每个类型各有一份） · 初值：`Map()`

```fx
var components<T: Component>: Map<Entity, T> = Map()
```

<a id="section-fn"></a>
## 函数

<a id="fn-spawn"></a>
### `extern fn` `spawn`

```fx
extern fn spawn() -> Entity
```

- 外部声明：`extern`

- 返回：[`Entity`](#struct-entity)

<a id="fn-destroy"></a>
### `extern fn` `destroy`

```fx
extern fn destroy(entity: Entity)
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `entity` | 值 | [`Entity`](#struct-entity) | — |

<a id="fn-emit"></a>
### `extern fn` `emit`

```fx
extern fn emit<T: Event>(value: T)
```

- 外部声明：`extern` · 泛型：`T`: [`Event`](#interface-event)

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `value` | 值 | `T` | — |

<a id="fn-events"></a>
### `extern fn` `events`

```fx
extern fn events<T: Event>() -> [T]
```

- 外部声明：`extern` · 泛型：`T`: [`Event`](#interface-event)

- 返回：`[T]`

<a id="fn-inputs"></a>
### `extern fn` `inputs`

```fx
extern fn inputs<T>() -> [T]
```

- 外部声明：`extern` · 泛型：`T`

- 返回：`[T]`

<a id="fn-query1"></a>
### `extern fn` `query1`

```fx
extern fn query1<A: Component>()
```

- 外部声明：`extern` · 泛型：`A`: [`Component`](#interface-component)

<a id="fn-query2"></a>
### `extern fn` `query2`

```fx
extern fn query2<A: Component, B: Component>()
```

- 外部声明：`extern` · 泛型：`A`: [`Component`](#interface-component)、`B`: [`Component`](#interface-component)

<a id="fn-query3"></a>
### `extern fn` `query3`

```fx
extern fn query3<A: Component, B: Component, C: Component>()
```

- 外部声明：`extern` · 泛型：`A`: [`Component`](#interface-component)、`B`: [`Component`](#interface-component)、`C`: [`Component`](#interface-component)

<a id="fn-query4"></a>
### `extern fn` `query4`

```fx
extern fn query4<A: Component, B: Component, C: Component, D: Component>()
```

- 外部声明：`extern` · 泛型：`A`: [`Component`](#interface-component)、`B`: [`Component`](#interface-component)、`C`: [`Component`](#interface-component)、`D`: [`Component`](#interface-component)

<a id="fn-pairs"></a>
### `extern fn` `pairs`

```fx
extern fn pairs()
```

- 外部声明：`extern`

<a id="section-form"></a>
## 声明形式

<a id="form-phase"></a>
### `form` `phase`

- 登记到：[`Phases`](#registry-phases)

```fx
form phase for Phases {
    after: after
    before: before
}
```

| 子句 | 条目字段 | 类型 |
| --- | --- | --- |
| `after` | `after` | `[Id<`[`Phases`](#registry-phases)`>]` |
| `before` | `before` | `[Id<`[`Phases`](#registry-phases)`>]` |

<a id="form-system"></a>
### `form` `system`

- 登记到：[`Systems`](#registry-systems)

```fx
form system for Systems {
    body: run
    in: phase
    after: after
    before: before
}
```

| 子句 | 条目字段 | 类型 |
| --- | --- | --- |
| 函数体（`body`） | `run` | `sim fn()` |
| `in` | `phase` | `Id<`[`Phases`](#registry-phases)`>` |
| `after` | `after` | `[Id<`[`Systems`](#registry-systems)`>]` |
| `before` | `before` | `[Id<`[`Systems`](#registry-systems)`>]` |
