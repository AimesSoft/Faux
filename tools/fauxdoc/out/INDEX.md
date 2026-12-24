# Faux 文档索引

共收录 **4** 个模块、**54** 项声明（执行域分布：`any` 2 · `sim` 2）。

## 模块列表

| 模块 | 执行域 | 声明数 | 分类构成 | 摘要 |
| --- | --- | ---: | --- | --- |
| [`std.core`](std.core.md) | `any` | 26 | 接口 1 · 函数 25 | — |
| [`std.game`](std.game.md) | `sim` | 21 | 接口 2 · 结构 3 · 接口实现 1 · 注册表 2 · 模块状态 1 · 函数 10 · 声明形式 2 | — |
| [`std.shell`](std.shell.md) | `sim` | 7 | 结构 2 · 唯一结构 1 · 函数 4 | — |
| [`std.tide`](std.tide.md) | `any` | 0 | — | — |

## 声明分类速查

| 类别 | 数量 |
| --- | ---: |
| [接口](#index-interface) | 3 |
| [结构](#index-struct) | 5 |
| [唯一结构](#index-unique-struct) | 1 |
| [接口实现](#index-impl) | 1 |
| [注册表](#index-registry) | 2 |
| [模块状态](#index-var) | 1 |
| [函数](#index-fn) | 39 |
| [声明形式](#index-form) | 2 |

<a id="index-interface"></a>
### 接口（3）

- [`TypeIndex`](std.core.md#interface-typeindex) — [`std.core`](std.core.md)
- [`Component`](std.game.md#interface-component) — [`std.game`](std.game.md)
- [`Event`](std.game.md#interface-event) — [`std.game`](std.game.md)

<a id="index-struct"></a>
### 结构（5）

- [`Entity`](std.game.md#struct-entity) — [`std.game`](std.game.md)
- [`Phase`](std.game.md#struct-phase) — [`std.game`](std.game.md)
- [`System`](std.game.md#struct-system) — [`std.game`](std.game.md)
- [`SaveSlot`](std.shell.md#struct-saveslot) — [`std.shell`](std.shell.md)
- [`WorldSnapshot`](std.shell.md#struct-worldsnapshot) — [`std.shell`](std.shell.md)

<a id="index-unique-struct"></a>
### 唯一结构（1）

- [`SaveTicket`](std.shell.md#unique-struct-saveticket) — [`std.shell`](std.shell.md)

<a id="index-impl"></a>
### 接口实现（1）

- [`impl<T: Component> TypeIndex<T> for Entity`](std.game.md#impl-typeindex-for-entity) — [`std.game`](std.game.md)

<a id="index-registry"></a>
### 注册表（2）

- [`Phases`](std.game.md#registry-phases) — [`std.game`](std.game.md)
- [`Systems`](std.game.md#registry-systems) — [`std.game`](std.game.md)

<a id="index-var"></a>
### 模块状态（1）

- [`components`](std.game.md#var-components) — [`std.game`](std.game.md)

<a id="index-fn"></a>
### 函数（39）

- [`abs`](std.core.md#fn-abs) — [`std.core`](std.core.md)
- [`min`](std.core.md#fn-min) — [`std.core`](std.core.md)
- [`max`](std.core.md#fn-max) — [`std.core`](std.core.md)
- [`clamp`](std.core.md#fn-clamp) — [`std.core`](std.core.md)
- [`floor`](std.core.md#fn-floor) — [`std.core`](std.core.md)
- [`sin_turns`](std.core.md#fn-sin_turns) — [`std.core`](std.core.md)
- [`cos_turns`](std.core.md#fn-cos_turns) — [`std.core`](std.core.md)
- [`format`](std.core.md#fn-format) — [`std.core`](std.core.md)
- [`print`](std.core.md#fn-print) — [`std.core`](std.core.md)
- [`Array.len`](std.core.md#fn-array-len) — [`std.core`](std.core.md)
- [`Array.first`](std.core.md#fn-array-first) — [`std.core`](std.core.md)
- [`Array.push`](std.core.md#fn-array-push) — [`std.core`](std.core.md)
- [`Array.pop`](std.core.md#fn-array-pop) — [`std.core`](std.core.md)
- [`Array.clear`](std.core.md#fn-array-clear) — [`std.core`](std.core.md)
- [`Array.contains`](std.core.md#fn-array-contains) — [`std.core`](std.core.md)
- [`Map.has`](std.core.md#fn-map-has) — [`std.core`](std.core.md)
- [`Map.remove`](std.core.md#fn-map-remove) — [`std.core`](std.core.md)
- [`Map.len`](std.core.md#fn-map-len) — [`std.core`](std.core.md)
- [`OrderedMap.has`](std.core.md#fn-orderedmap-has) — [`std.core`](std.core.md)
- [`OrderedMap.remove`](std.core.md#fn-orderedmap-remove) — [`std.core`](std.core.md)
- [`OrderedMap.len`](std.core.md#fn-orderedmap-len) — [`std.core`](std.core.md)
- [`Set.insert`](std.core.md#fn-set-insert) — [`std.core`](std.core.md)
- [`Set.remove`](std.core.md#fn-set-remove) — [`std.core`](std.core.md)
- [`Set.has`](std.core.md#fn-set-has) — [`std.core`](std.core.md)
- [`Set.len`](std.core.md#fn-set-len) — [`std.core`](std.core.md)
- [`spawn`](std.game.md#fn-spawn) — [`std.game`](std.game.md)
- [`destroy`](std.game.md#fn-destroy) — [`std.game`](std.game.md)
- [`emit`](std.game.md#fn-emit) — [`std.game`](std.game.md)
- [`events`](std.game.md#fn-events) — [`std.game`](std.game.md)
- [`inputs`](std.game.md#fn-inputs) — [`std.game`](std.game.md)
- [`query1`](std.game.md#fn-query1) — [`std.game`](std.game.md)
- [`query2`](std.game.md#fn-query2) — [`std.game`](std.game.md)
- [`query3`](std.game.md#fn-query3) — [`std.game`](std.game.md)
- [`query4`](std.game.md#fn-query4) — [`std.game`](std.game.md)
- [`pairs`](std.game.md#fn-pairs) — [`std.game`](std.game.md)
- [`SaveSlot.custom`](std.shell.md#fn-saveslot-custom) — [`std.shell`](std.shell.md)
- [`snapshot`](std.shell.md#fn-snapshot) — [`std.shell`](std.shell.md)
- [`save_ticket`](std.shell.md#fn-save_ticket) — [`std.shell`](std.shell.md)
- [`write_save`](std.shell.md#fn-write_save) — [`std.shell`](std.shell.md)

<a id="index-form"></a>
### 声明形式（2）

- [`phase`](std.game.md#form-phase) — [`std.game`](std.game.md)
- [`system`](std.game.md#form-system) — [`std.game`](std.game.md)
