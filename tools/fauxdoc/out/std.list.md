# `std.list`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`numbers`](#fn-numbers)
  - [`filled`](#fn-filled)
  - [`Array.last`](#fn-array-last)
  - [`Array.index_of`](#fn-array-index_of)
  - [`Array.find`](#fn-array-find)
  - [`Array.any`](#fn-array-any)
  - [`Array.all`](#fn-array-all)
  - [`Array.count`](#fn-array-count)
  - [`Array.best`](#fn-array-best)
  - [`Array.lower_bound`](#fn-array-lower_bound)
  - [`Array.map`](#fn-array-map)
  - [`Array.filter`](#fn-array-filter)
  - [`Array.fold`](#fn-array-fold)
  - [`Array.slice`](#fn-array-slice)
  - [`Array.zip`](#fn-array-zip)
  - [`Array.unique`](#fn-array-unique)
  - [`Array.swap`](#fn-array-swap)
  - [`Array.reverse`](#fn-array-reverse)
  - [`Array.append`](#fn-array-append)
  - [`Array.insert_at`](#fn-array-insert_at)
  - [`Array.remove_at`](#fn-array-remove_at)
  - [`Array.swap_remove`](#fn-array-swap_remove)
  - [`Array.sort`](#fn-array-sort)
  - [`Array.sort_by`](#fn-array-sort_by)
  - [`merge_runs`](#fn-merge_runs)

<a id="section-fn"></a>
## 函数

<a id="fn-numbers"></a>
### `fn` `numbers`

从 `low` 数到 `high` 之前：`numbers(0, 3)` 是 `[0, 1, 2]`。

```fx
fn numbers(low: i32, high: i32) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `low` | 值 | `i32` | — |
| `high` | 值 | `i32` | — |

- 返回：`[i32]`

<a id="fn-filled"></a>
### `fn` `filled`

`count` 个一样的东西。

```fx
fn filled<T>(count: i32, item: T) -> [T]
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `count` | 值 | `i32` | — |
| `item` | 值 | `T` | — |

- 返回：`[T]`

<a id="fn-array-last"></a>
### `fn` `Array.last`

```fx
fn Array.last<T>(self: ref [T]) -> T?
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |

- 返回：`T?`

<a id="fn-array-index_of"></a>
### `fn` `Array.index_of`

第一个等于 `item` 的在哪里。

```fx
fn Array.index_of<T>(self: ref [T], item: T) -> i32?
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `item` | 值 | `T` | — |

- 返回：`i32?`

<a id="fn-array-find"></a>
### `fn` `Array.find`

第一个合格的在哪里。

```fx
fn Array.find<T>(self: ref [T], good: fn(T) -> bool) -> i32?
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `good` | 值 | `fn(T) -> bool` | — |

- 返回：`i32?`

<a id="fn-array-any"></a>
### `fn` `Array.any`

有没有合格的；空数组没有。

```fx
fn Array.any<T>(self: ref [T], good: fn(T) -> bool) -> bool
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `good` | 值 | `fn(T) -> bool` | — |

- 返回：`bool`

<a id="fn-array-all"></a>
### `fn` `Array.all`

是不是全都合格；空数组算是。

```fx
fn Array.all<T>(self: ref [T], good: fn(T) -> bool) -> bool
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `good` | 值 | `fn(T) -> bool` | — |

- 返回：`bool`

<a id="fn-array-count"></a>
### `fn` `Array.count`

有几个合格的。

```fx
fn Array.count<T>(self: ref [T], good: fn(T) -> bool) -> i32
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `good` | 值 | `fn(T) -> bool` | — |

- 返回：`i32`

<a id="fn-array-best"></a>
### `fn` `Array.best`

得分最高的那个在哪里，并列时取靠前的；空数组没有。要最低的，就把得分取负。

```fx
fn Array.best<T, S>(self: ref [T], score: fn(T) -> S) -> i32?
```

- 泛型：`T`、`S`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `score` | 值 | `fn(T) -> S` | — |

- 返回：`i32?`

<a id="fn-array-lower_bound"></a>
### `fn` `Array.lower_bound`

从小到大排好的数组里，第一个不小于 `item` 的位置；全都更小时是数组的长度。

```fx
fn Array.lower_bound<T>(self: ref [T], item: T) -> i32
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `item` | 值 | `T` | — |

- 返回：`i32`

<a id="fn-array-map"></a>
### `fn` `Array.map`

```fx
fn Array.map<T, U>(self: ref [T], f: fn(T) -> U) -> [U]
```

- 泛型：`T`、`U`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `f` | 值 | `fn(T) -> U` | — |

- 返回：`[U]`

<a id="fn-array-filter"></a>
### `fn` `Array.filter`

```fx
fn Array.filter<T>(self: ref [T], keep: fn(T) -> bool) -> [T]
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `keep` | 值 | `fn(T) -> bool` | — |

- 返回：`[T]`

<a id="fn-array-fold"></a>
### `fn` `Array.fold`

从 `first` 开始，把元素一个个并进来：`xs.fold(0, fn(sum: i32, x: i32) { sum + x })`。

```fx
fn Array.fold<T, A>(self: ref [T], first: A, step: fn(A, T) -> A) -> A
```

- 泛型：`T`、`A`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `first` | 值 | `A` | — |
| `step` | 值 | `fn(A, T) -> A` | — |

- 返回：`A`

<a id="fn-array-slice"></a>
### `fn` `Array.slice`

从 `from` 到 `to` 之前的一段。两端超出数组时按数组的边界截。

```fx
fn Array.slice<T>(self: ref [T], from: i32, to: i32) -> [T]
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `from` | 值 | `i32` | — |
| `to` | 值 | `i32` | — |

- 返回：`[T]`

<a id="fn-array-zip"></a>
### `fn` `Array.zip`

两个数组配成对，长的那个多出来的不要。

```fx
fn Array.zip<T, U>(self: ref [T], other: ref [U]) -> [(T, U)]
```

- 泛型：`T`、`U`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |
| `other` | `ref` | `[U]` | — |

- 返回：`[(T, U)]`

<a id="fn-array-unique"></a>
### `fn` `Array.unique`

去掉重复的，留下每种第一次出现的那个。逐个比较，适合不太长的数组。

```fx
fn Array.unique<T>(self: ref [T]) -> [T]
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[T]` | — |

- 返回：`[T]`

<a id="fn-array-swap"></a>
### `fn` `Array.swap`

```fx
fn Array.swap<T>(self: inout [T], i: i32, j: i32)
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `i` | 值 | `i32` | — |
| `j` | 值 | `i32` | — |

<a id="fn-array-reverse"></a>
### `fn` `Array.reverse`

```fx
fn Array.reverse<T>(self: inout [T])
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |

<a id="fn-array-append"></a>
### `fn` `Array.append`

把另一个数组接在后面。

```fx
fn Array.append<T>(self: inout [T], other: ref [T])
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `other` | `ref` | `[T]` | — |

<a id="fn-array-insert_at"></a>
### `fn` `Array.insert_at`

插在第 `at` 个之前，后面的依次后移；`at` 等于长度时就是追加。

```fx
fn Array.insert_at<T>(self: inout [T], at: i32, item: T)
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `at` | 值 | `i32` | — |
| `item` | 值 | `T` | — |

<a id="fn-array-remove_at"></a>
### `fn` `Array.remove_at`

取走第 `at` 个，后面的依次前移。

```fx
fn Array.remove_at<T>(self: inout [T], at: i32) -> T
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `at` | 值 | `i32` | — |

- 返回：`T`

<a id="fn-array-swap_remove"></a>
### `fn` `Array.swap_remove`

取走第 `at` 个，用最后一个补上它的位置。不保持次序，但不管数组多长都一样快。

```fx
fn Array.swap_remove<T>(self: inout [T], at: i32) -> T
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `at` | 值 | `i32` | — |

- 返回：`T`

<a id="fn-array-sort"></a>
### `fn` `Array.sort`

从小到大排好。元素应当是数。

```fx
fn Array.sort<T>(self: inout [T])
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |

<a id="fn-array-sort_by"></a>
### `fn` `Array.sort_by`

按 `before(a, b)`（`a` 是否应当排在 `b` 前面）排好。排序是稳定的：不分先后的保持原来的次序。

```fx
fn Array.sort_by<T>(self: inout [T], before: fn(T, T) -> bool)
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[T]` | — |
| `before` | 值 | `fn(T, T) -> bool` | — |

<a id="fn-merge_runs"></a>
### `fn` `merge_runs`

把 `from` 里长为 `width` 的相邻两段两两并起来，写进 `into`。

```fx
fn merge_runs<T>(into: inout [T], from: ref [T], width: i32, before: fn(T, T) -> bool)
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `into` | `inout` | `[T]` | — |
| `from` | `ref` | `[T]` | — |
| `width` | 值 | `i32` | — |
| `before` | 值 | `fn(T, T) -> bool` | — |
