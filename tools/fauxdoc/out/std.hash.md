# `std.hash`

执行域：`any`

## 目录

- [函数](#section-fn)
  - [`mix`](#fn-mix)
  - [`seeded`](#fn-seeded)
  - [`finish`](#fn-finish)
  - [`hash`](#fn-hash)
  - [`hash2`](#fn-hash2)
  - [`hash3`](#fn-hash3)
  - [`hash_text`](#fn-hash_text)
  - [`seed_from`](#fn-seed_from)
  - [`fraction`](#fn-fraction)

<a id="section-fn"></a>
## 函数

<a id="fn-mix"></a>
### `fn` `mix`

把一个数揉进 `state`，得到新的 `state`。要散列一串数，就从 `seeded` 开始依次揉进去，最后 `finish`。

```fx
fn mix(state: i64, value: i64) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `state` | 值 | `i64` | — |
| `value` | 值 | `i64` | — |

- 返回：`i64`

<a id="fn-seeded"></a>
### `fn` `seeded`

从种子得到最初的 `state`。相邻的种子得到毫不相干的结果。

```fx
fn seeded(seed: i32) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |

- 返回：`i64`

<a id="fn-finish"></a>
### `fn` `finish`

最后再打散一次。每一位输入都会影响结果的每一位。

```fx
fn finish(state: i64) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `state` | 值 | `i64` | — |

- 返回：`i64`

<a id="fn-hash"></a>
### `fn` `hash`

一个、两个、三个整数的散列，各带一个种子。

```fx
fn hash(seed: i32, x: i32) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `i32` | — |

- 返回：`i64`

<a id="fn-hash2"></a>
### `fn` `hash2`

```fx
fn hash2(seed: i32, x: i32, y: i32) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |

- 返回：`i64`

<a id="fn-hash3"></a>
### `fn` `hash3`

```fx
fn hash3(seed: i32, x: i32, y: i32, z: i32) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `x` | 值 | `i32` | — |
| `y` | 值 | `i32` | — |
| `z` | 值 | `i32` | — |

- 返回：`i64`

<a id="fn-hash_text"></a>
### `fn` `hash_text`

文本的散列，适合拿名字当种子：`rng(seed_from("小岛"))`。

```fx
fn hash_text(seed: i32, text: Text) -> i64
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `seed` | 值 | `i32` | — |
| `text` | 值 | `Text` | — |

- 返回：`i64`

<a id="fn-seed_from"></a>
### `fn` `seed_from`

用文本得到一个种子。

```fx
fn seed_from(text: Text) -> i32
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `text` | 值 | `Text` | — |

- 返回：`i32`

<a id="fn-fraction"></a>
### `fn` `fraction`

把 32 位的散列当成 `[0, 1)` 里的小数。

```fx
fn fraction(hashed: i64) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `hashed` | 值 | `i64` | — |

- 返回：`fix`
