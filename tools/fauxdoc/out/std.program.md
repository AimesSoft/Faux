# `std.program`

执行域：`sim`

## 目录

- [函数](#section-fn)
  - [`current_program`](#fn-current_program)（`extern`）
  - [`inspect_definition`](#fn-inspect_definition)（`extern`）
  - [`observe_field`](#fn-observe_field)（`extern`）
  - [`inspect_frames`](#fn-inspect_frames)（`extern`）
  - [`build_change`](#fn-build_change)（`extern`）
  - [`revise_definition`](#fn-revise_definition)（`extern`）
  - [`patch_integer`](#fn-patch_integer)（`extern`）
  - [`analyze_change`](#fn-analyze_change)（`extern`）
  - [`request_adoption`](#fn-request_adoption)（`extern`）
  - [`request_migration`](#fn-request_migration)（`extern`）
  - [`adoption_result`](#fn-adoption_result)（`extern`）
  - [`forget_result`](#fn-forget_result)（`extern`）
  - [`read_property`](#fn-read_property)（`extern`）
  - [`compose_changes`](#fn-compose_changes)（`extern`）
  - [`preview_edits`](#fn-preview_edits)（`extern`）
  - [`quote_text`](#fn-quote_text)（`extern`）
  - [`replace_property`](#fn-replace_property)（`extern`）

<a id="section-fn"></a>
## 函数

<a id="fn-current_program"></a>
### `extern fn` `current_program`

```fx
extern fn current_program() -> Text
```

- 外部声明：`extern`

- 返回：`Text`

<a id="fn-inspect_definition"></a>
### `extern fn` `inspect_definition`

```fx
extern fn inspect_definition(id: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-observe_field"></a>
### `extern fn` `observe_field`

```fx
extern fn observe_field(id: Text, limit: i32) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `Text` | — |
| `limit` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-inspect_frames"></a>
### `extern fn` `inspect_frames`

```fx
extern fn inspect_frames(region: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `region` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-build_change"></a>
### `extern fn` `build_change`

```fx
extern fn build_change(edits: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `edits` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-revise_definition"></a>
### `extern fn` `revise_definition`

```fx
extern fn revise_definition(id: Text, body: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `Text` | — |
| `body` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-patch_integer"></a>
### `extern fn` `patch_integer`

```fx
extern fn patch_integer(id: Text, target: Text, site: Text, operation: Text, value: i32) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `id` | 值 | `Text` | — |
| `target` | 值 | `Text` | — |
| `site` | 值 | `Text` | — |
| `operation` | 值 | `Text` | — |
| `value` | 值 | `i32` | — |

- 返回：`Text`

<a id="fn-analyze_change"></a>
### `extern fn` `analyze_change`

```fx
extern fn analyze_change(change: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `change` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-request_adoption"></a>
### `extern fn` `request_adoption`

```fx
extern fn request_adoption(change: Text) -> i64
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `change` | 值 | `Text` | — |

- 返回：`i64`

<a id="fn-request_migration"></a>
### `extern fn` `request_migration`

```fx
extern fn request_migration(change: Text, migration: Text) -> i64
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `change` | 值 | `Text` | — |
| `migration` | 值 | `Text` | — |

- 返回：`i64`

<a id="fn-adoption_result"></a>
### `extern fn` `adoption_result`

```fx
extern fn adoption_result(request: i64) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `request` | 值 | `i64` | — |

- 返回：`Text`

<a id="fn-forget_result"></a>
### `extern fn` `forget_result`

工作提交后释放该编号的结果。等待中的申请仍会尝试采用，释放后查询返回 Unknown。

```fx
extern fn forget_result(request: i64)
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `request` | 值 | `i64` | — |

<a id="fn-read_property"></a>
### `extern fn` `read_property`

```fx
extern fn read_property(document: Text, pointer: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `document` | 值 | `Text` | — |
| `pointer` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-compose_changes"></a>
### `extern fn` `compose_changes`

按数组顺序合并绑定到本工作版本的变更，检查整批依赖和组合。失败时返回含 error 的对象。

```fx
extern fn compose_changes(changes: [Text]) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `changes` | 值 | `[Text]` | — |

- 返回：`Text`

<a id="fn-preview_edits"></a>
### `extern fn` `preview_edits`

按当前工作版本检查编辑数组。返回变更、影响与候选定义，名称为空时查候选目录。冲突时返回错误和可选位置，不申请采用。

```fx
extern fn preview_edits(edits:Text, name:Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `edits` | 值 | `Text` | — |
| `name` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-quote_text"></a>
### `extern fn` `quote_text`

把任意文本编码成一个 JSON 字符串，可用于替换名称或文本字面量。

```fx
extern fn quote_text(content: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `content` | 值 | `Text` | — |

- 返回：`Text`

<a id="fn-replace_property"></a>
### `extern fn` `replace_property`

用一个 JSON 值替换文档中已有的 JSON Pointer 位置，返回新文档。失败时返回含 error 的对象，不改程序。

```fx
extern fn replace_property(document: Text, pointer: Text, value: Text) -> Text
```

- 外部声明：`extern`

| 参数 | 传递 | 类型 | 默认值 |
| --- | --- | --- | --- |
| `document` | 值 | `Text` | — |
| `pointer` | 值 | `Text` | — |
| `value` | 值 | `Text` | — |

- 返回：`Text`
