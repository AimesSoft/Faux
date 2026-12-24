# `std.machine`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`Array.after`](#fn-array-after)
  - [`Array.reachable`](#fn-array-reachable)

<a id="section-fn"></a>
## 函数

<a id="fn-array-after"></a>
### `fn` `Array.after`

遇到 `event` 之后的状态。表里没有这一条就保持原样；有几条都合适时，排在前面的算数。

```fx
fn Array.after<S, E>(self: ref [(S, E, S)], state: S, event: E) -> S
```

- 泛型：`S`、`E`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[(S, E, S)]` | — |
| `state` | 值 | `S` | — |
| `event` | 值 | `E` | — |

- 返回：`S`

<a id="fn-array-reachable"></a>
### `fn` `Array.reachable`

从 `state` 出发能走到的所有状态，包括它自己。检查有没有永远到不了的状态时用。

```fx
fn Array.reachable<S, E>(self: ref [(S, E, S)], state: S) -> [S]
```

- 泛型：`S`、`E`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | `[(S, E, S)]` | — |
| `state` | 值 | `S` | — |

- 返回：`[S]`
