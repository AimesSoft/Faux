# `std.collections`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Ring`](#struct-ring)
  - [`Groups`](#struct-groups)
- [函数](#section-fn)
  - [`Array.heap_push`](#fn-array-heap_push)
  - [`Array.heap_pop`](#fn-array-heap_pop)
  - [`priority_at`](#fn-priority_at)
  - [`exchange`](#fn-exchange)
  - [`ring`](#fn-ring)
  - [`Ring.slot`](#fn-ring-slot)
  - [`Ring.is_full`](#fn-ring-is_full)
  - [`Ring.push_back`](#fn-ring-push_back)
  - [`Ring.push_front`](#fn-ring-push_front)
  - [`Ring.pop_front`](#fn-ring-pop_front)
  - [`Ring.pop_back`](#fn-ring-pop_back)
  - [`groups`](#fn-groups)
  - [`Groups.leader`](#fn-groups-leader)
  - [`Groups.same`](#fn-groups-same)
  - [`Groups.size_of`](#fn-groups-size_of)
  - [`Groups.join`](#fn-groups-join)

<a id="section-struct"></a>
## 结构

<a id="struct-ring"></a>
### `struct` `Ring`

只记次序，东西放在自己的长度为 `size` 的数组里：

    var recent = ring(3)
    lines[recent.push_back()] = "新消息"      // 满了就挤掉最旧的
    for i in 0..recent.count { print(lines[recent.slot(i)]) }

```fx
struct Ring
```

#### 字段 `size`

- 类型：`i32`

```fx
size: i32
```

#### 字段 `head`

- 类型：`i32` · 默认值：`0`

```fx
head: i32 = 0
```

#### 字段 `count`

- 类型：`i32` · 默认值：`0`

```fx
count: i32 = 0
```

<a id="struct-groups"></a>
### `struct` `Groups`

`above[i]` 是同组里更靠近代表的一个；自己指自己的是代表，它的 `sizes` 是全组的人数。

```fx
struct Groups
```

#### 字段 `above`

- 类型：`[i32]`

```fx
above: [i32]
```

#### 字段 `sizes`

- 类型：`[i32]`

```fx
sizes: [i32]
```

#### 字段 `count`

- 类型：`i32`

```fx
count: i32
```

<a id="section-fn"></a>
## 函数

<a id="fn-array-heap_push"></a>
### `fn` `Array.heap_push`

放进去一个。

```fx
fn Array.heap_push<T>(self: inout [(i32, T)], priority: i32, item: T)
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[(i32, T)]` | — |
| `priority` | 值 | `i32` | — |
| `item` | 值 | `T` | — |

<a id="fn-array-heap_pop"></a>
### `fn` `Array.heap_pop`

取出优先级最小的，连同优先级；空了是 `none`。优先级相同的谁先出来不保证，但每次运行都一样。

```fx
fn Array.heap_pop<T>(self: inout [(i32, T)]) -> (i32, T)?
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | `[(i32, T)]` | — |

- 返回：`(i32, T)?`

<a id="fn-priority_at"></a>
### `fn` `priority_at`

```fx
fn priority_at<T>(heap: ref [(i32, T)], at: i32) -> i32
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `heap` | `ref` | `[(i32, T)]` | — |
| `at` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-exchange"></a>
### `fn` `exchange`

```fx
fn exchange<T>(heap: inout [(i32, T)], i: i32, j: i32)
```

- 泛型：`T`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `heap` | `inout` | `[(i32, T)]` | — |
| `i` | 值 | `i32` | — |
| `j` | 值 | `i32` | — |

<a id="fn-ring"></a>
### `fn` `ring`

```fx
fn ring(size: i32) -> Ring
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `size` | 值 | `i32` | — |

- 返回：[`Ring`](#struct-ring)

<a id="fn-ring-slot"></a>
### `fn` `Ring.slot`

从头数第 `i` 个放在哪一格。

```fx
fn Ring.slot(self: Ring, i: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Ring`](#struct-ring) | — |
| `i` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-ring-is_full"></a>
### `fn` `Ring.is_full`

```fx
fn Ring.is_full(self: Ring) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | 值 | [`Ring`](#struct-ring) | — |

- 返回：`bool`

<a id="fn-ring-push_back"></a>
### `fn` `Ring.push_back`

在尾部占一格，返回该写在哪里。已经满了就让出最前面的一个。

```fx
fn Ring.push_back(self: inout Ring) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Ring`](#struct-ring) | — |

- 返回：`i32`

<a id="fn-ring-push_front"></a>
### `fn` `Ring.push_front`

在头部占一格。已经满了就让出最后面的一个。

```fx
fn Ring.push_front(self: inout Ring) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Ring`](#struct-ring) | — |

- 返回：`i32`

<a id="fn-ring-pop_front"></a>
### `fn` `Ring.pop_front`

取走头部的一个，返回它在哪里；空了是 `none`。

```fx
fn Ring.pop_front(self: inout Ring) -> i32?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Ring`](#struct-ring) | — |

- 返回：`i32?`

<a id="fn-ring-pop_back"></a>
### `fn` `Ring.pop_back`

取走尾部的一个。

```fx
fn Ring.pop_back(self: inout Ring) -> i32?
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Ring`](#struct-ring) | — |

- 返回：`i32?`

<a id="fn-groups"></a>
### `fn` `groups`

```fx
fn groups(count: i32) -> Groups
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `count` | 值 | `i32` | — |

- 返回：[`Groups`](#struct-groups)

<a id="fn-groups-leader"></a>
### `fn` `Groups.leader`

`i` 所在组的代表。

```fx
fn Groups.leader(self: inout Groups, i: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Groups`](#struct-groups) | — |
| `i` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-groups-same"></a>
### `fn` `Groups.same`

```fx
fn Groups.same(self: inout Groups, a: i32, b: i32) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Groups`](#struct-groups) | — |
| `a` | 值 | `i32` | — |
| `b` | 值 | `i32` | — |

- 返回：`bool`

<a id="fn-groups-size_of"></a>
### `fn` `Groups.size_of`

所在的组有多少个。

```fx
fn Groups.size_of(self: inout Groups, i: i32) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Groups`](#struct-groups) | — |
| `i` | 值 | `i32` | — |

- 返回：`i32`

<a id="fn-groups-join"></a>
### `fn` `Groups.join`

把两组并成一组；本来就是一组时返回 `false`。

```fx
fn Groups.join(self: inout Groups, a: i32, b: i32) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Groups`](#struct-groups) | — |
| `a` | 值 | `i32` | — |
| `b` | 值 | `i32` | — |

- 返回：`bool`
