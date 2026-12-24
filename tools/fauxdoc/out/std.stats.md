# `std.stats`

执行域：`any`

## 目录

- [结构](#section-struct)
  - [`Tally`](#struct-tally)
- [函数](#section-fn)
  - [`total`](#fn-total)
  - [`mean`](#fn-mean)
  - [`variance`](#fn-variance)
  - [`deviation`](#fn-deviation)
  - [`quantile`](#fn-quantile)
  - [`histogram`](#fn-histogram)
  - [`tally`](#fn-tally)
  - [`Tally.add`](#fn-tally-add)
  - [`Tally.deviation`](#fn-tally-deviation)

<a id="section-struct"></a>
## 结构

<a id="struct-tally"></a>
### `struct` `Tally`

一边来数据一边统计，不用把数据都留着：帧时间、伤害、得分。

```fx
struct Tally
```

#### 字段 `count`

- 类型：`i32` · 默认值：`0`

```fx
count: i32 = 0
```

#### 字段 `mean`

- 类型：`fix` · 默认值：`0.0`

```fx
mean: fix = 0.0
```

#### 字段 `spread`

- 类型：`fix` · 默认值：`0.0`

```fx
spread: fix = 0.0
```

#### 字段 `low`

- 类型：`fix` · 默认值：`0.0`

```fx
low: fix = 0.0
```

#### 字段 `high`

- 类型：`fix` · 默认值：`0.0`

```fx
high: fix = 0.0
```

<a id="section-fn"></a>
## 函数

<a id="fn-total"></a>
### `fn` `total`

加起来。

```fx
fn total(xs: ref [fix]) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `xs` | `ref` | `[fix]` | — |

- 返回：`fix`

<a id="fn-mean"></a>
### `fn` `mean`

平均数。

```fx
fn mean(xs: ref [fix]) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `xs` | `ref` | `[fix]` | — |

- 返回：`fix`

<a id="fn-variance"></a>
### `fn` `variance`

方差：离平均数的距离平方的平均。

```fx
fn variance(xs: ref [fix]) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `xs` | `ref` | `[fix]` | — |

- 返回：`fix`

<a id="fn-deviation"></a>
### `fn` `deviation`

标准差，和数据同一个单位。

```fx
fn deviation(xs: ref [fix]) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `xs` | `ref` | `[fix]` | — |

- 返回：`fix`

<a id="fn-quantile"></a>
### `fn` `quantile`

排好序后走到 `share`（0 到 1）那里的数，落在两个数之间时按比例取。`quantile(&xs, 0.5)` 是中位数。

```fx
fn quantile(xs: ref [fix], share: fix) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `xs` | `ref` | `[fix]` | — |
| `share` | 值 | `fix` | — |

- 返回：`fix`

<a id="fn-histogram"></a>
### `fn` `histogram`

把 `low` 到 `high` 平分成 `bins` 份，数每份里落了几个。范围外的算进两头的那一份。

```fx
fn histogram(xs: ref [fix], low: fix, high: fix, bins: i32) -> [i32]
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `xs` | `ref` | `[fix]` | — |
| `low` | 值 | `fix` | — |
| `high` | 值 | `fix` | — |
| `bins` | 值 | `i32` | — |

- 返回：`[i32]`

<a id="fn-tally"></a>
### `fn` `tally`

```fx
fn tally() -> Tally
```

- 返回：[`Tally`](#struct-tally)

<a id="fn-tally-add"></a>
### `fn` `Tally.add`

```fx
fn Tally.add(self: inout Tally, x: fix)
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `inout` | [`Tally`](#struct-tally) | — |
| `x` | 值 | `fix` | — |

<a id="fn-tally-deviation"></a>
### `fn` `Tally.deviation`

```fx
fn Tally.deviation(self: ref Tally) -> fix
```

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `self` | `ref` | [`Tally`](#struct-tally) | — |

- 返回：`fix`
