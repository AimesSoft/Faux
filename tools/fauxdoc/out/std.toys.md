# `std.toys`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`life`](#fn-life)
  - [`lives_on`](#fn-lives_on)
  - [`rule_step`](#fn-rule_step)
  - [`grow`](#fn-grow)
  - [`grow_one`](#fn-grow_one)
  - [`turtle`](#fn-turtle)

<a id="section-fn"></a>
## 函数

<a id="fn-life"></a>
### `fn` `life`

下一代。活的周围有两三个活的就继续活，死的周围正好三个就活过来。地图的左右、上下是接起来的。

```fx
fn life(area: Area, cells: ref [bool]) -> [bool]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `area` | 值 | [`Area`](std.grid.md#struct-area) | — |
| `cells` | `ref` | `[bool]` | — |

- 返回：`[bool]`

<a id="fn-lives_on"></a>
### `fn` `lives_on`

生死的规矩。给它打补丁就是另一种宇宙。

```fx
fn lives_on(alive: bool, around: i32) -> bool
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `alive` | 值 | `bool` | — |
| `around` | 值 | `i32` | — |

- 返回：`bool`

<a id="fn-rule_step"></a>
### `fn` `rule_step`

一维的细胞自动机。`rule` 是 0 到 255 的编号：30 号像随机，90 号画出三角形套三角形，110 号能算任何东西。

```fx
fn rule_step(rule: i32, cells: ref [bool]) -> [bool]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `rule` | 值 | `i32` | — |
| `cells` | `ref` | `[bool]` | — |

- 返回：`[bool]`

<a id="fn-grow"></a>
### `fn` `grow`

每一轮把每个字符按规则换掉，没有规则的不变。`grow("A", [("A", "AB"), ("B", "A")], 5)` 长出斐波那契数列的长度。
长得很快，轮数别太多。

```fx
fn grow(seed: Text, rules: [(Text, Text)], rounds: i32) -> Text
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `Text` | — |
| `rules` | 值 | `[(Text, Text)]` | — |
| `rounds` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-grow_one"></a>
### `fn` `grow_one`

```fx
fn grow_one(code: i32, rules: [(Text, Text)]) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `code` | 值 | `i32` | — |
| `rules` | 值 | `[(Text, Text)]` | — |

- 返回：`[i32]`

<a id="fn-turtle"></a>
### `fn` `turtle`

一只听话的海龟照着文字走，返回画过的每条线段。`F` 往前走 1 并画线，`f` 只走不画，
`+` 和 `-` 左转右转 `turn` 圈，`[` 记住现在的位置，`]` 回到上次记住的地方。别的字符不理会。

```fx
fn turtle(program: Text, turn: fix) -> [(Vec2, Vec2)]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `program` | 值 | `Text` | — |
| `turn` | 值 | `fix` | — |

- 返回：`[(`[`Vec2`](std.vec.md#struct-vec2)`, `[`Vec2`](std.vec.md#struct-vec2)`)]`
