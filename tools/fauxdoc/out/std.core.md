# `std.core`

执行域：`any`

## 目录

- [接口](#section-interface)
  - [`TypeIndex`](#interface-typeindex)
- [函数](#section-fn)
  - [`abs`](#fn-abs)（`extern`）
  - [`min`](#fn-min)（`extern`）
  - [`max`](#fn-max)（`extern`）
  - [`clamp`](#fn-clamp)（`extern`）
  - [`floor`](#fn-floor)（`extern`）
  - [`sin_turns`](#fn-sin_turns)（`extern`）
  - [`cos_turns`](#fn-cos_turns)（`extern`）
  - [`format`](#fn-format)（`extern`）
  - [`text_len`](#fn-text_len)（`extern`）
  - [`text_take`](#fn-text_take)（`extern`）
  - [`text_drop`](#fn-text_drop)（`extern`）
  - [`text_contains`](#fn-text_contains)（`extern`）
  - [`print`](#fn-print)（`extern`）
  - [`Array.len`](#fn-array-len)（`extern`）
  - [`Array.first`](#fn-array-first)（`extern`）
  - [`Array.push`](#fn-array-push)（`extern`）
  - [`Array.pop`](#fn-array-pop)（`extern`）
  - [`Array.clear`](#fn-array-clear)（`extern`）
  - [`Array.contains`](#fn-array-contains)（`extern`）
  - [`Map.has`](#fn-map-has)（`extern`）
  - [`Map.remove`](#fn-map-remove)（`extern`）
  - [`Map.len`](#fn-map-len)（`extern`）
  - [`OrderedMap.has`](#fn-orderedmap-has)（`extern`）
  - [`OrderedMap.remove`](#fn-orderedmap-remove)（`extern`）
  - [`OrderedMap.len`](#fn-orderedmap-len)（`extern`）
  - [`Set.insert`](#fn-set-insert)（`extern`）
  - [`Set.remove`](#fn-set-remove)（`extern`）
  - [`Set.has`](#fn-set-has)（`extern`）
  - [`Set.len`](#fn-set-len)（`extern`）

<a id="section-interface"></a>
## 接口

<a id="interface-typeindex"></a>
### `interface` `TypeIndex`

```fx
interface TypeIndex<T>
```

#### 关联类型

- `type Store: Index<Self>`

#### 关联位置

- `alias store: Store`

#### 已有实现

- [`impl<T: Component> TypeIndex<T> for Entity`](std.game.md#impl-typeindex-for-entity)（目标类型：[`Entity`](std.game.md#struct-entity)，模块 [`std.game`](std.game.md)）

<a id="section-fn"></a>
## 函数

<a id="fn-abs"></a>
### `extern fn` `abs`

```fx
extern fn abs<T>(x: T) -> T pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `T` | — |

- 返回：`T`

<a id="fn-min"></a>
### `extern fn` `min`

```fx
extern fn min<T>(a: T, b: T) -> T pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `T` | — |
| `b` | 值 | `T` | — |

- 返回：`T`

<a id="fn-max"></a>
### `extern fn` `max`

```fx
extern fn max<T>(a: T, b: T) -> T pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `a` | 值 | `T` | — |
| `b` | 值 | `T` | — |

- 返回：`T`

<a id="fn-clamp"></a>
### `extern fn` `clamp`

```fx
extern fn clamp<T>(x: T, low: T, high: T) -> T pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `T` | — |
| `low` | 值 | `T` | — |
| `high` | 值 | `T` | — |

- 返回：`T`

<a id="fn-floor"></a>
### `extern fn` `floor`

```fx
extern fn floor(x: fix) -> fix pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `x` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-sin_turns"></a>
### `extern fn` `sin_turns`

以"圈"为单位的正弦和余弦：1.0 是一整圈。模拟域里它们的结果在所有平台上逐位相同。

```fx
extern fn sin_turns(turns: fix) -> fix pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `turns` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-cos_turns"></a>
### `extern fn` `cos_turns`

```fx
extern fn cos_turns(turns: fix) -> fix pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `turns` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-format"></a>
### `extern fn` `format`

```fx
extern fn format<T>(value: T, digits: i32 = 0) -> Text pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `value` | 值 | `T` | — |
| `digits` | 值 | `i32` | `0` |

- 返回：`Text`

<a id="fn-text_len"></a>
### `extern fn` `text_len`

以 Unicode 标量值计数；不会将中文或四字节字符拆成字节。

```fx
extern fn text_len(text: Text) -> i32 pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |

- 返回：`i32`

<a id="fn-text_take"></a>
### `extern fn` `text_take`

返回至多 count 个标量值组成的前缀，负数按零处理。

```fx
extern fn text_take(text: Text, count: i32) -> Text pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |
| `count` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text_drop"></a>
### `extern fn` `text_drop`

跳过开头至多 count 个 Unicode 标量值，负数按零处理。

```fx
extern fn text_drop(text: Text, count: i32) -> Text pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |
| `count` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-text_contains"></a>
### `extern fn` `text_contains`

匹配连续子串，区分大小写。空串总是命中。

```fx
extern fn text_contains(text: Text, part: Text) -> bool pure
```

- 外部声明：`extern` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |
| `part` | 值 | `Text` | — |

- 返回：`bool`

<a id="fn-print"></a>
### `extern fn` `print`

```fx
extern fn print(line: Text)
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `line` | 值 | `Text` | — |

<a id="fn-array-len"></a>
### `extern fn` `Array.len`

```fx
extern fn Array.len<T>(self: ref [T]) -> i32 pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |

- 返回：`i32`

<a id="fn-array-first"></a>
### `extern fn` `Array.first`

```fx
extern fn Array.first<T>(self: ref [T]) -> T? pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |

- 返回：`T?`

<a id="fn-array-push"></a>
### `extern fn` `Array.push`

```fx
extern fn Array.push<T>(self: inout [T], item: T) pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `item` | 值 | `T` | — |

<a id="fn-array-pop"></a>
### `extern fn` `Array.pop`

```fx
extern fn Array.pop<T>(self: inout [T]) -> T? pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |

- 返回：`T?`

<a id="fn-array-clear"></a>
### `extern fn` `Array.clear`

```fx
extern fn Array.clear<T>(self: inout [T]) pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |

<a id="fn-array-contains"></a>
### `extern fn` `Array.contains`

```fx
extern fn Array.contains<T>(self: ref [T], item: T) -> bool pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `item` | 值 | `T` | — |

- 返回：`bool`

<a id="fn-map-has"></a>
### `extern fn` `Map.has`

```fx
extern fn Map.has<K, V>(self: ref Map<K, V>, key: K) -> bool pure
```

- 外部声明：`extern` · 泛型：`K`、`V` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `Map<K, V>` | — |
| `key` | 值 | `K` | — |

- 返回：`bool`

<a id="fn-map-remove"></a>
### `extern fn` `Map.remove`

```fx
extern fn Map.remove<K, V>(self: inout Map<K, V>, key: K) -> V? pure
```

- 外部声明：`extern` · 泛型：`K`、`V` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `Map<K, V>` | — |
| `key` | 值 | `K` | — |

- 返回：`V?`

<a id="fn-map-len"></a>
### `extern fn` `Map.len`

```fx
extern fn Map.len<K, V>(self: ref Map<K, V>) -> i32 pure
```

- 外部声明：`extern` · 泛型：`K`、`V` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `Map<K, V>` | — |

- 返回：`i32`

<a id="fn-orderedmap-has"></a>
### `extern fn` `OrderedMap.has`

```fx
extern fn OrderedMap.has<K, V>(self: ref OrderedMap<K, V>, key: K) -> bool pure
```

- 外部声明：`extern` · 泛型：`K`、`V` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `OrderedMap<K, V>` | — |
| `key` | 值 | `K` | — |

- 返回：`bool`

<a id="fn-orderedmap-remove"></a>
### `extern fn` `OrderedMap.remove`

```fx
extern fn OrderedMap.remove<K, V>(self: inout OrderedMap<K, V>, key: K) -> V? pure
```

- 外部声明：`extern` · 泛型：`K`、`V` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `OrderedMap<K, V>` | — |
| `key` | 值 | `K` | — |

- 返回：`V?`

<a id="fn-orderedmap-len"></a>
### `extern fn` `OrderedMap.len`

```fx
extern fn OrderedMap.len<K, V>(self: ref OrderedMap<K, V>) -> i32 pure
```

- 外部声明：`extern` · 泛型：`K`、`V` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `OrderedMap<K, V>` | — |

- 返回：`i32`

<a id="fn-set-insert"></a>
### `extern fn` `Set.insert`

```fx
extern fn Set.insert<T>(self: inout Set<T>, item: T) -> bool pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `Set<T>` | — |
| `item` | 值 | `T` | — |

- 返回：`bool`

<a id="fn-set-remove"></a>
### `extern fn` `Set.remove`

```fx
extern fn Set.remove<T>(self: inout Set<T>, item: T) -> bool pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `Set<T>` | — |
| `item` | 值 | `T` | — |

- 返回：`bool`

<a id="fn-set-has"></a>
### `extern fn` `Set.has`

```fx
extern fn Set.has<T>(self: ref Set<T>, item: T) -> bool pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `Set<T>` | — |
| `item` | 值 | `T` | — |

- 返回：`bool`

<a id="fn-set-len"></a>
### `extern fn` `Set.len`

```fx
extern fn Set.len<T>(self: ref Set<T>) -> i32 pure
```

- 外部声明：`extern` · 泛型：`T` · 断言：`pure`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `Set<T>` | — |

- 返回：`i32`
