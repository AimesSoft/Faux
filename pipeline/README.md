# 装载管线（`pipeline/`）

本目录实现 Faux 的装载管线（`faux-pipeline`），负责将核心形分发制品依次完成链接、数据阶段冻结、效果检查、补丁织入，并降级为执行形。

## 与其他目录的关系

- 上游消费 `compiler/`（`fauxc emit`）产出的核心形 JSON 制品。
- 下游产出 `exec/` 定义的执行形，并供 `native/` 与 `regionlab/` 调用。
- `compare.py` 用 `compiler/` 的参考解释器和 `formal/` 的 Lean 核心形参考实现作逐帧对照。

## 构建与运行

在仓库根目录执行测试：

```sh
cargo test --manifest-path pipeline/Cargo.toml
```

构建后可直接运行命令行入口：

```sh
cargo build --release --manifest-path pipeline/Cargo.toml
./pipeline/target/release/faux-pipeline <制品目录> <脚本.json> [--control <会话脚本.json>] [--facts] <本体模块> [--mods <模组模块>…]
```

在仓库根目录运行一致性用例的逐帧对照：

```sh
python3 pipeline/compare.py
```

## 可再次编辑的发布物

从仓库根目录执行。下面的 `reference` 命令每次创建一个新参考实例。

```sh
cargo build --locked --offline --manifest-path pipeline/Cargo.toml
tool="${CARGO_TARGET_DIR:-pipeline/target}/debug/faux-pipeline"
out=$(mktemp -d)
"$tool" release pack "$out/p" examples/evolving/service.fx
"$tool" release append "$out/p" "$out/pa" examples/evolving/rule.fx
"$tool" release inspect "$out/pa" rule::double
"$tool" release append "$out/pa" "$out/pab" examples/evolving/correction.fx
"$tool" release frames "$out/pab" service::receive
"$tool" release impact "$out/pa" "$out/pab"
"$tool" release reference "$out/pab" service::receive '["two"]'
"$tool" release remove "$out/pab" "$out/restored" correction rule
```

`pack` 固定标准库依赖、模块顺序、语言版本、结构化语法和织入前的类型图。后续作者只需上次输出和自己的扩展。`correction` 选择 `rule.double` 子句中的一次 `weight` 调用。参考调用输出 5。单独撤销 `rule` 会导致 `correction` 失去目标。

`frames` 展示全速中端内联后的帧、原始子句、调用点及生效层。帧号仅适用于此版本的指定函数，不表示运行时机器地址。

`inspect` 省略名称时列出定义。指定名称时返回来源、修订、使用位置、位置引用的目标、按组合顺序排列的子句及未知范围。下面的结构化编辑给一个函数结果加 1。

```sh
printf '%s\n' '[{"patch":"policy::increase","target":"rule::weight","op":"add","value":1}]' > "$out/edits"
"$tool" release change "$out/pab" "$out/delta" "$out/edits"
"$tool" release derive "$out/pab" "$out/next" "$out/delta"
"$tool" release reference "$out/next" service::receive '["two"]'
```

这次输出 6。`change` 检查整批编辑并绑定基础版本，`derive` 核对版本后重新检查并发布。仅编辑当前版本可用 `release edit 输入 输出 编辑文件`。操作还支持 `scale`、`replace`、`atLeast`、`atMost`。指定 `key` 可以选中 `inspect` 返回的值表达式。调用节点保留实参求值，具名调用的 `$expr` 节点包含整个表达式。

同批多个 `patch` 可以引入同一包中的不同子句。包序取各包首次出现的次序，包内按编辑顺序声明。匿名函数内部的表达式也可以用查询返回的完整派生身份和节点键选取。

同一编辑数组可包含 `{"add":"模块源码"}`、`{"module":语法树}` 和 `{"remove":"扩展模块名"}`。Rust 接口见 `faux_pipeline::release`。发布格式目前使用项目内部 AST 编码，读取时会重新检查完整语法图，不读取来源路径。仅使用普通格式 1 模块目录时不包含上述语法图。

## 修订函数体或子句体

`revise` 在原词法环境中替换完整的块。函数签名、类型、状态根和子句的参数保持原样，外部实现不可修改。同一批可以修订多个体。新发布物保留初次引入时的语法和绑定来源，重复修订不累计旧版本。

```sh
cat > "$out/revisions" <<'JSON'
[
  {"revise":"rule::weight","body":"{ value * 4 }"},
  {"revise":"rule::double","body":"{ if message == \"two\" { #paid weight(1) } else { next(message) } }",
   "targets":{"correction::premium":"paid"}}
]
JSON
"$tool" release edit "$out/pab" "$out/revised" "$out/revisions"
"$tool" release reference "$out/revised" service::receive '["two"]'
"$tool" release inspect "$out/revised" rule::weight
```

输出为 7。对比修订前的 `inspect`，`origin` 保持原值，`revision` 改变。旧子句要从原有调用移到新位置时，用 `targets` 把依赖它的子句明确对应到新块里的具名位置。若旧目标丢失、选择不唯一或调用绑定改变，缺少明确对应时整批失败。也可以在同一批撤销旧子句所在的扩展。程序内的 `std.program.build_change` 接受相同的编辑数组文本。

`body` 也可直接接受 `inspect` 返回的 `editableBody` 对象。这包含块的语法树和按表达式编号索引的状态类型实参。可以修改树中的值，或从其他程序取出一个块移植到此处。块内编号必须唯一，装入时会分配新的文件内编号。块内自由名字在目标声明的环境中解析，原实例的变量值和资源不会随块转移。外部声明、没有独立语法块的派生声明和标量调整的 `editableBody` 为空。

## 字段、来源和写入者

`inspect` 同样接受 `模块::记录.字段` 和 `模块::枚举.变体`。`origin` 记引入包、位置与传递依赖来源，扩展字段指向引入它的扩展。`implementations` 列出全速与开放两种优化形依赖该成员或其布局的前提。`through` 表示被内联的区域。如果无法获得优化形，`unavailable` 会说明原因。

```sh
"$tool" release pack "$out/panel" examples/evolving/panel.fx
"$tool" release append "$out/panel" "$out/ui" examples/evolving/inspector.fx
"$tool" release inspect "$out/ui" panel::State.width
"$tool" release observe "$out/ui" panel::edit '["abc"]' > "$out/record"
"$tool" release inspect "$out/ui" panel::State.input "$out/record"
```

`writers.possible` 来自赋值与投影的静态分析，`writers.unknown` 保留别名、可写参数、外部和间接调用等未知范围。`writers.observed` 无记录时为 `null`。示例记录中只有 `panel::edit` 写入输入框。观察仅限指定版本、给定参数和独立参考实例从初值开始的一次根工作，覆盖持久位置赋值与部分容器操作。故障时不导出观察，挂起时不继续推进。跨版本记录会被拒绝。
