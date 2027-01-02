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

只对照 Rust 源码解释器与装载管线时，加 `--pipeline-only`。下面的命令使用离线缓存，另行构建控制脚本需要的 Web 会话库。

```sh
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${TMPDIR:-/tmp}/faux-target}"
cargo build --locked --offline --release --manifest-path compiler/Cargo.toml --bin fauxc
cargo build --locked --offline --release --manifest-path compiler/Cargo.toml -p faux-web
cargo build --locked --offline --release --manifest-path pipeline/Cargo.toml
python3 -B pipeline/compare.py --pipeline-only --no-build --timeout 900
```

若需要在发射前检查快照寿命，编译器会提前检查具体实例。这时接口冲突等错误可能在写出制品前触发。脚本分别报告前端拒绝、发射前的实例检查拒绝和独立装载器拒绝。预期拒绝按原文件、行号和错误类别核对。

从仓库根目录离线复验可编辑工程，第二条命令只检查一个分类。

```sh
python3 pipeline/check_projects.py
python3 pipeline/check_projects.py 'patches/*'
```

脚本按 `conformance/` 的入口、输入、帧数和控制操作运行。对预期拒绝的程序，普通发布物和工程编译必须给出相同的拒绝。管线和参考编译器的诊断都必须符合预期文件、行号和规则。

对可编译的程序，脚本重开结构化归档和完整归档，再仅凭源码工程与对应记录重建，检查完整归档字节和逐帧快照。随后在内存里改动一个字面量或表达式并重复验证。修改版每帧的总预算和模组燃料各为 50,000。两个版本都和从源码独立编译的参考会话对照。修订和独立重编对故障节点的编号不同时，还要核对文件和原文字节区间。

标准运行器的输入类型可用 `shop.stock.Reading`、`shop.stock::Reading` 或唯一短名 `Reading`。同名类型必须指定模块。JSON 快照中，资源、登记表及记录或枚举在各自组内重名时使用点分全名。组件名为 `id` 时也加模块名，实体自身的 `id` 仍是编号。名称由装载时的声明决定，不随本次实际出现的事件或实体改变。磁盘存档沿用全名，旧存档中的唯一短名仍可读取。见[双模块差分](tests/runner.rs)和[存档测试](../compiler/tests/save.rs)。

## 可再次编辑的发布物

从仓库根目录执行。下面的 `reference` 命令每次创建一个新参考实例。

```sh
cargo build --locked --offline --manifest-path pipeline/Cargo.toml
tool="${CARGO_TARGET_DIR:-pipeline/target}/debug/faux-pipeline"
out=$(mktemp -d)
"$tool" release pack "$out/p" examples/evolving/service.fox
"$tool" release append "$out/p" "$out/pa" examples/evolving/rule.fox
"$tool" release inspect "$out/pa" rule::double
"$tool" release append "$out/pa" "$out/pab" examples/evolving/correction.fox
"$tool" release frames "$out/pab" service::receive
"$tool" release impact "$out/pa" "$out/pab"
"$tool" release reference "$out/pab" service::receive '["two"]'
"$tool" release remove "$out/pab" "$out/restored" correction rule
```

`pack` 固定标准库依赖、模块顺序、语言版本、结构化语法和织入前的类型图。后续作者只需上次输出和自己的扩展。`correction` 选择 `rule.double` 子句中的一次 `weight` 调用。参考调用输出 5。单独撤销 `rule` 会导致 `correction` 失去目标。

发布物和结构化变更的 JSON 文档最多可嵌套 256 层对象或数组，字符串中的括号不计入。语法节点会占用多层容器。重开用 `Release::decode`，从字节读变更可用 `faux_pipeline::release::decode_document::<Change>`。超过上限的编辑会在生成版本前返回错误。见[往返与超限测试](tests/release_documents.rs)。

完整发布物的参考实例与两种原生交付配置共用 `std.program`。下面第一项调用返回发布物版本，第二项由程序查询自己的定义，第三项申请修改 `score`，发起请求的旧工作仍返回 2。

```sh
"$tool" release pack "$out/notebook" examples/evolving/self_edit.fox
"$tool" release reference "$out/notebook" notebook::version '[]'
"$tool" release reference "$out/notebook" notebook::describe '["notebook::score"]'
"$tool" release reference "$out/notebook" notebook::revise '[3]'
```

`release reference` 调用完就退出，输入文件保持原样。要继续读取采用结果或再次发布，可在[宿主](../runtime/host/README.md)中打开同一发布物并保留实例。依次调用 `notebook::revise(3)`、`notebook::status()`、`notebook::score(1)` 得到 2、`Adopted`、5，再用 `export` 取得新的定义图。观察窗口只记入成功提交的工作，采用新版本时清空。挂起任务的采用请求等到排空才结算，试验分支若自行换版，原晋升计划就会过期。

`Release::compile` 把 `use` 引入的内嵌标准库、传递依赖和类型下标实现需要的基础库写入初版。显式给出的同名模块优先。编制变更时也会固定新引入的库。`Release::from_syntax` 要求传入完整模块。解码发布物和应用已编制的变更时不会从接收端补库。早期归档若缺少实际引用的模块，需要用原库重新编制。见[依赖往返测试](tests/release_dependencies.rs)。

Rust 的 `Release::instantiate` 和 `Revision::from_release` 保留完整定义图。追加和撤销会核对原有语法、类型图和引入记录。只有类型化模块的 `Revision::from_modules` 没有可编辑发布物，不自动绑定 `std.program`。参考执行示例与反例见 [program.rs](tests/program.rs)，三种执行的相同工作历史见 [self_edit.rs](../runtime/host/tests/self_edit.rs)。

`frames` 展示全速中端内联后的帧、原始子句、调用点及生效层。帧号仅适用于此版本的指定函数，不表示运行时机器地址。活实例可用 [faux-live 或 std.program](../examples/evolving/self_edit.md) 查询选定实现及其展开树。

`inspect` 省略名称时列出定义。指定名称时返回来源、修订、使用位置、位置引用的目标、按组合顺序排列的子句及未知范围。下面的结构化编辑给一个函数结果加 1。

```sh
printf '%s\n' '[{"patch":"policy::increase","target":"rule::weight","op":"add","value":1}]' > "$out/edits"
"$tool" release change "$out/pab" "$out/delta" "$out/edits"
"$tool" release derive "$out/pab" "$out/next" "$out/delta"
"$tool" release reference "$out/next" service::receive '["two"]'
```

这次输出 6。`change` 检查整批编辑并绑定基础版本，`derive` 核对版本后重新检查并发布。仅编辑当前版本可用 `release edit 输入 输出 编辑文件`。操作还支持 `scale`、`replace`、`atLeast`、`atMost`。指定 `key` 可以选中 `inspect` 返回的值表达式。

对直接调用和函数值调用，`spot` 或 `e17` 作用于实参求好后的调用。换成 `spot$expr` 或 `e17$expr` 就包含目标和实参的求值。没有标签的调用首次选中整式后才需要生成外层节点。函数值的 `next` 可以重新传参，沿用已求出的函数和捕获。修订时把 `#spot f(n)` 改成 `#spot g(n)` 需要明确给出对应，即使二者签名相同。见[函数值调用](tests/indirect_sites.rs)。

对 `let handle=f; let cb=handle; #spot cb(n)`，只改实参可以保留已有子句。把 `handle` 的初值换成 `g` 需要明确对应。查询位置和预检新旧候选时，`callee.bindings` 从 `cb` 依次列到 `handle`，`callee.source` 指出计算函数值的节点。可以比较 `/selectors/0/callee/source/op/local/slot` 与 `/selectors/0/candidates/0/callee/source/op/local/slot` 得到 `f` 与 `g`。遇到借用或可写位置就停止追溯。实际执行的函数仍属于 `indirect` 未知范围。对取过可写位置的局部，后续代码变化可能需要人工确认。见[独立装载与原地修订](tests/capture_rebinding.rs)和[程序核对候选](../native/tests/indirect_sites.rs)。

对 `match (f,g) { (cb,_) => #spot cb(n) }`，`callee.pattern` 给出模式所属节点、分支号和取值路径，编号从 0 开始。`path` 中的每一步是分量序号和变体名，元组的变体名为 `null`。`callee.subject` 是被匹配的输入节点。此处 `path` 为 `[[0,null]]`，`callee.selected.op.local.slot` 为 `f`。改用 `(_,cb)` 或改为匹配 `(g,f)` 都须明确对应，预检可见候选改取 `g`。只改成 `cb(n+1)` 可保留已有对应。自动对应保守核对整份模式输入。遍历时无法静态确定本次取出的函数，不提供 `selected`。

匿名函数从外层取得被调者时，`callee.source` 可能只显示 `capture0`。沿 `callee.captures` 从内到外查看每层的 `owner`、`bindings` 和 `source`。交换捕获顺序、只改调用实参时，只要仍取同一绑定，就可以保留原对应。捕获槽号没变、来源从 `f` 换成 `g` 时，需要明确对应。直接修订匿名函数请使用查询到的完整 `editableTarget.owner`。整体重交外层体会引入新的匿名函数。

`b17` 选取源程序中的块，`s17$stmt` 选取整句，编号来自被编辑版本。`s17` 这样的内部操作不能替代整句。作者给出的标签优先。跳过 `return` 时会复查正常退出路径能否给出所需结果。整句绑定只能用前后通知或恰好执行一次 `next()` 的包围通知。见[结构化位置和重绑](tests/structured_sites.rs)。

`start #spot submit(n)` 和 `schedule(#spot send(n), frames: delay())` 在实参、默认值和延迟求好后进入 `spot`。这里的 `next` 每执行一次就排一份工作。排队交出 `unit`，后续工作按自己的入口执行。替换 `spot$expr` 也会略过延迟的求值。`next` 自身、内建运算和变体构造器只有整式位置。见[排队与延迟](tests/queued_sites.rs)。

`target` 也可以直接指向有通知体的子句。省略 `key` 或写 `"$entry"` 就只包装这段通知体。例如在已有 `patch raise on quote.adjust { map(x) { x+1 } }` 的模块 `tax` 上，追加下面这条变更。

```json
[{"patch":"again::raise","target":"tax::raise","op":"add","value":5}]
```

通知入口只在原通知实际执行时进入。它不接收新实参，外层 `around { next()+host.x }` 可以读原通知已经绑定的 `x`。外层的 `next()` 只求原通知体，原通知内的 `next` 仍指向原来的下游。通知中提前返回的值也会经过入口包装。`at body` 选择入口内的块。块中提前返回会跳过块上的结果映射。`before` 和 `after` 的体只交出 `unit`。同一声明的第二条通知用 `tax::raise@2` 选择，后续依次编号。`add`、`scale`、`at_least` 和 `at_most` 的常量调整量用 `revise` 修改。参见[通知入口与词法捕获](tests/clause_entry.rs)和[运行中的程序继续修改上次发布的子句](../native/tests/clause_entry.rs)。

补丁的 `order` 约束作用于整个声明。同一补丁的多条通知连续展开。按包序和声明序从就绪的声明中逐次选择，静态关闭的补丁参与排序但不执行。`inspect` 的 `order` 列出约束目标、方向 `after`、是否可选 `optional` 及当前是否绑定 `bound`，被引用方的 `uses` 列出写下该约束的补丁。仅在模块缺席时忽略显式可选的约束。

`{"revise":"sale::adjust","condition":true,"body":"{ allow() }"}` 只修订现有的 `when`，按原声明位置检查布尔类型、效果与引用。同一补丁的多条通知共用 `condition.owner`，一批中仅能改一次条件，可与通知体分别修订。`condition.editableBody` 和 `condition.introducedBody` 分别是当前与引入时的结构化条件。条件中的匿名函数也可以独立查询和修订。

`at when` 选中整个条件，`at when > call sale.allow` 选中条件中求完参数后的那次调用。每条通知在自己的入口执行修改后的条件。结构化变更用 `condition.owner` 和 `condition.sites` 中的键寻址。条件中的调用改名或分叉时，可在同一项条件修订的 `targets` 中显式指定新位置。预检候选只来自该条件，不能把条件上的子句移入通知体。见[条件修改与反例](tests/guard_sites.rs)。

同一条件由多条通知共用时，查询被调函数的 `uses` 只列出一次源码中的调用。可将其中的 `owner` 与 `key` 直接用于编辑，影响分析覆盖共享该条件的全部通知。各通知的修订路径都回指共享的源码位置。同一条件中的两次调用各占一个位置。常量折叠前的条件也有可查询的类型图。见[程序自行修改与 LSP 对照](tests/release_lsp.rs)。

带标签的调用即使保留了目标函数，新增同名局部也可能改变后续子句捕获的变量。无法唯一对应时，预检返回原位置与候选的 `captures`，作者可用 `targets` 明确确认。枚举附加分支按模式标签、负载位置和变量名核对捕获。见[捕获迁移与反例](tests/capture_rebinding.rs)。

`linear around` 与包围整句绑定的通知在组合后复查。每条正常返回路径必须恰好进入下游一次，任何执行前缀都不能再次进入。对子句入口、表达式和内部 `next()` 的修改也参与检查。若不能证明次数约束，编译或装载会拒绝该组合。格式 1 的旧完整发布物可从保留的语法恢复 `linear` 声明，旧的单独核心形模块没有记录该声明。见[组合与独立装载](tests/linear_sites.rs)。

查询返回的 `active` 表示该定义在本版执行图中保留。恒假条件下的子句、其内部的子句和匿名函数有类型化的 `sites` 和 `uses`，仍可编辑、显式重绑并在重发后启用。关闭期间它们没有执行入口。运行时条件是否满足取决于本次调用，不能从 `active` 推断。

较早的格式 1 发布物曾把顺序通知的动态条件写成体内分支，把函数值调用记成单个位置，或把后续工作的返回类型记在排队节点上。`release` 用保留的语法重建完整旧图。只有旧图完全一致且当前类型检查通过时才转换。新版本中 `map` 和 `after` 都在进入下游前判定条件。发生转换时版本标识会变化，绑定旧版本的变更需按新版本重新检查，原生目录需重新构建和签名。见[兼容与反例](tests/release_guards.rs)。

跨版本装载单独编译的子句时，身份账核对锚点对应的目标。标签保留但改读另一个状态根、换字段或改调另一个函数，须给出明确对应。调用和整式分别核对。声明或字段的唯一 `was` 改名可沿用原有引用。单独发射的临时记录投影仍按值处理，和子句一起编译时的结果相同。见[跨版装载检查](tests/capture_rebinding.rs)和[命令行回归](../conformance/lineage.py)。

格式 1 模块的 `patchGroups` 表记录每个声明的身份、通知数和约束，独立装载时 `before` 随写下它的包生效。没有该表的旧模块沿用平铺通知的 `after`。完整发布物重开时从语法和绑定复核分组，旧发布物可补回缺失的整张表。见[子句组合与反例](tests/open_clauses.rs)。

同批多个 `patch` 可以引入同一包中的不同子句。包序取各包首次出现的次序，包内按编辑顺序声明。可以在同一批里选取新函数、新子句内部的调用、修订后的新标签，也可在同一个源模块前后插入该包的结构化子句。目标可以稍后声明。替换体的参数按目标位置的调用槽命名为 `arg0`、`arg1` 等，后续修订时可以使用。匿名函数内部的表达式也可以用查询返回的完整派生身份和节点键选取。

已经发布的扩展也可以继续追加子句。例如 `[{"patch":"fee::raise","target":"base::amount","op":"add","value":4}]` 在已有扩展 `fee` 中加入 `raise`，保留模块顺序、原声明和先前的绑定。附带工程时写在原文件末尾。新增子句单独记录引入身份，可以继续修订或重绑。基础模块不接受这种追加。见[分批追加和重绑](tests/existing_patch.rs)、[生成登记位置](tests/appended_generated.rs)和[运行中的程序追加并修订子句](../native/tests/project_addition.rs)。

编辑源码工程时，在已有模块的文件中新写的普通 `fn`、`task` 和类型上的方法同样单独记录引入身份，基础模块和扩展都可以。发布物把新函数排在该模块原有声明之后，原文保留作者写下的位置，重读时按引入记录对应。原有声明、子句和它们的序号、绑定不变。后来修订出的匿名函数若引用新增的方法，也把它们的引入身份记入自己的来源。引用新增的普通函数时不记，以免已有工程的修订号改变。不能归为这种新增的结构变化仍按撤下并重新引入检查。结构化编辑数组目前没有对应的操作。见[新增函数](tests/project_functions.rs)、[新增方法](tests/project_methods.rs)和[活动实例采用、重发后继续编辑](../native/tests/project_functions.rs)。

已有模块里新写的 `struct`、`unique struct` 和 `enum` 也按这种方式加入，可以和使用它们的函数、方法写在同一批。字段、变体、默认值和回退随类型引入，它们的来源都计入这次追加，之后可以分别修订或成为补丁目标。写了 `was`、外部类型、接口实现、登记和状态仍按原规则重新引入，因此新类型若同时带 `impl` 或成为组件、事件，整个模块会重新引入。删除、改名或改变变体集合也不算新增，写回同名同文的类型得到另一份来源，存着旧类型的状态会阻止采用。后来引入的模块若使用、扩展或修补追加的类型，引入记录会写明是哪一次追加，重开时核对仍保留的原始语法中写出的名字，缺少或不符都拒绝。推断出来的类型与函数一样只登记，不强制核对，因为别处的修订会改变它。修订掉的引用无从核对，按合法的历史接受。归档没有防伪，这项核对只查出记录与语法不一致。工程合并除函数体外，也核对签名、字段、变体、扩展和方法名中写到的类型。见[新增类型](tests/project_types.rs)和[两种交付后端的活动实例](../native/tests/project_types.rs)。

已有 `struct` 和 `extend` 的字段也各有引入身份，包括后来追加的类型。与类型同时写下的字段沿用类型的来源，以后单独加入的字段以自己的引入记录为来源。字段次序决定布局和表键的次序，因此发布物保留作者写下的次序，引入记录另存每条改过的声明现在的字段表，逐项写明是引入时的第几个字段，还是后来加入的字段及其首次语法。字段表与引入时相同就不再记录。旧归档没有这一项，来源和版本号不变。

`was` 在首次写下新字段时说明改名，派生时记下旧字段的来源。采用时按这份记录找旧值，来源和类型都相同才自动沿用，与旧名后来属于谁无关。字段保留下来以后，可以删去这句说明，也可以恢复原来那句，身份不变。改成别的旧名则按重新引入处理。连续改名要逐版采用，跨过中间版本时由采用者写明。迁移按字段核对来源，不同分支各自加入的同名字段不能互相接手旧值。同一批中，保留下来的声明撤下一个字段、另一模块又给出同名字段时，派生直接拒绝。

后来引入的模块若写到单独加入的字段，引入记录会写明是哪一次加入的，以原文为准，初值折叠成常量或补丁关闭都不影响。构造、补丁目标、表单和关联位置写明了字段所属的类型，重开时与追加的类型一样强制核对。`x.f` 和 `x with { f: … }` 的字段由 `x` 的推断类型决定，别处的修订会改变它，只登记，不核对。

工程合并时，草稿新写或改写的成员单独检查，相邻成员没有改动就不重查。按位置合并不知道字段的边界，合并后每个字段还要与三方比较的结果一致，否则要求确认，例如一侧把 `fee` 改名，另一侧只调换它与相邻字段的次序。双方都改过同一个字段的默认值时，按语法结构合并，构造的字段和具名实参按名字对应，得不出唯一结果就要求确认，例如双方各自增减了其中的语句。同一个旧字段在两侧的去处不同时也要确认。草稿撤下的字段不能在同一批里又被结构化编辑修订。

由检查点恢复的实例先用写下检查点的版本恢复，再采用新版，旧值照常补上默认值。程序自己写的存档（`fauxsave-v1`）没有字段来源，新版读到缺少字段的旧存档时拒绝整份读入，当前会话不变。存档也证明不了同名同布局的类型是否曾经撤下重写。见[字段测试](tests/project_fields.rs)和[活动实例与检查点](../native/tests/project_fields.rs)。

`x.f()` 的目标由 `x` 的类型决定，名字解析阶段看不到。编译器把每处调用选中的方法、接口方法或函数字段另外交给发布层，与词法绑定一起逐处比较。保留下来的调用改选了新方法时，变更被拒绝。整批编辑、独立变更的组合、撤销和工程合并使用同一检查。双方都改过的函数体没有共同的节点号，工程合并先按名字对齐顶层声明，再按各自原文的字节位置找到合并结果中的同一处引用，比较它绑定的声明或局部变量，以及引用处的类型。接收者换了类型时，后面的字段、下标和内建操作也会改变含义，因此同样需要确认。新写的补丁还要核对选中的位置、操作和捕获的宿主变量。选中的操作若引用两侧各自追加的同名函数、方法或类型，即使现在的原文相同，两者的来源也不同，需要确认。引用以选中的原文为准：其中每个名字绑定的声明、每个表达式的类型都算，遇到花括号停下，里面的代码只由外面的操作安排何时执行。选中的本身是块时只看它的结果，匿名函数连同函数体一起算。没有写出的实参和字段沿默认值的表达式继续。语句标签选的是位置，可以改写那条语句。合并时如果语句原文没有改，里面名字绑定的声明和类型就不能改变，它自己执行的每处间接调用也不能换成别的函数。局部变量只比较类型，它的值从哪里来可以修改，包括改初值和在前面插入同名的变量，与选中表达式时相同，也不取决于语句以什么结尾。单线编辑由同一位作者完成，不作这项比较。间接调用先找到被调值取自哪里，再作同样的比较：沿局部变量、常量、状态初值和字段默认值往回追踪，只看实际取用的分量和决定分支的条件。取自可写的局部、状态或组件时不逐一分析写入，从引入到实际读取之间，可能写到那里的语句须全部相同，否则请作者确认。变量和状态按整个计算，组件按类型计算，不区分字段、下标和实体。借入的形参可能就是某个状态或组件，按可能重叠处理。前面的调用、省略的实参和已安装的补丁会不会改写状态，以链接后的效果为准，会改写的也算在内。经过的位置上安装的补丁和省略的实参也在宿主里执行，因此进入它们的表达式作同样的比较。具名函数只比较是不是同一条声明，当场调用或交给被调函数的匿名函数还要比较函数体。

补丁体内部不分先后，拿不准时宁可多请作者确认。包住这次调用的补丁，或装在前面语句上的补丁，若可能写到相关位置，同一位置上的补丁作为一组比较，包括条件、补丁体、装在它们上面的补丁，以及它们读到的内容和选中的值。例外只看补丁的种类：整条语句上的 `before` 先于语句执行，读不到语句里面的改动；`after`、`map`、`replace`、数值调整和新增分支若没有会调用外部函数的条件，不影响已经执行到的调用。`around` 可能不止一次执行 `next()`，或补丁体上还装有 `around` 时，按会重复进入处理。匹配上装有新增分支时，匹配输入按整个值比较，不只看用到的分量。因此，这些补丁或它们读到的宿主代码改动后，即使实际没有换掉被调函数，也可能要求确认。

进入函数之前的事不追踪，包括调用者传入的值和装在函数入口上的补丁。选中的调用写在通知体内时，只看这一条通知。其他通知在进入它之前造成的状态变化不追踪，包括同一补丁的其他通知，装在这一条通知入口上的补丁仍参与比较。静态关闭的补丁不执行，只比较里面写出的来源，不追踪其中的调用和装在它上面的补丁。选中的间接调用只在一侧参与链接时，例如另一侧启用了所在的补丁，一律要求确认。没有链接的代码里，作者的标签与自动编号相同时（例如 `#e5`）分不清指的是哪一个，也要求确认。变体回退改写后，`match` 可能选中别的分支，这种变化目前不报告。被调函数自己的函数体可以继续修改。方法所属的类型也按名字的解析结果比较。

函数、方法和接口的声明头可以单独修订，编辑写作 `{"signature":"rule::weight","declaration":"fn weight(value: i32, by: i32 = 2) -> i32"}`，不含函数体。函数体的变化在同批另写 `revise`。适用于普通 `fn`、`task`、类型上的方法、`extern fn`、实现中的方法、用声明形式登记的回调和接口：

- 实现中的方法以它的符号为名，例如 `m::$impl.3.score`，声明头写作 `fn score(self, by: i32) -> i32`。实现的泛型和约束属于 `impl`，改动它们仍随模块重新引入。
- 接口写出整条声明。只能改各方法的签名，增删、改名、换序和改关联类型仍随模块重新引入。
- 登记的回调写作普通函数。登记条目、表和状态都不受影响。
- 补丁的通知也用这项编辑改写形参名、`around` 的结果标注和 `map`、`after` 的绑定名，声明头写作 `around(value, by)`，第二条通知起在名称后加 `@序号`。

源码草稿会自动产生同样的编辑。`change` 把文本固定为语法，`defaults` 列出沿用现有默认值的形参。同批用 `revise` 修订默认值或其中的匿名函数时，也要把那个形参列入 `defaults`，否则报告重复。`inspect` 返回的 `editableSignature` 和 `introducedSignature` 可以直接用作 `declaration`，后者用于撤回。同名形参、没有变的类型、默认值和函数体沿用原来的节点号。写回原文时只重写变了的那一段，形参之间和函数体里的注释不动。

按旧签名写下的调用在新签名下含义不变时，函数保留原来的来源。这类变化只有在末尾新增有默认值的形参、给原有形参补默认值，以及公开私有的函数或接口。归档不另作记录，重开时把当前的头部与引入时的头部再比较一次。其他变化让这个函数或接口重新引入，`origin` 出现 `addition`，序号不变，引入记录的 `signatures` 保存最近一次的声明。改回原来的签名也是新的引入。模块、状态、其他函数，以及没有改写的实现和约束的来源都不变。匿名函数的来源计入写下它的声明：外层函数重新引入时，写在它的函数体和形参默认值里的匿名函数即使没有改写，来源也随之改变；写在别的声明里的不变，包括引用了这个函数的。外层签名属于上述兼容变化时，匿名函数的来源同样不变。`extern fn` 由宿主实现，任何签名变化都按重新引入处理。

重新引入时，没有改写的旧调用逐处比较调用计划。每个旧实参须对应同名、同类型、同传递方式的形参，结果类型不变，多出的形参取默认值。写出的实参先求值，省略的默认值随后按声明次序求值，因此需要求值的默认值要保持相对次序，也不能删去。默认值是字面常量且没有装补丁的形参没有这个限制。函数值按位置接收实参，引用处还要求形参的名字和次序不变。接口方法的调用按接口中的签名比较，只涉及改过的那个方法。修订函数体会给整段代码重新编号，其中没有改写的引用仍按旧用法核对。是否改写按实参逐个判断：没写名字的仍是第几个这样的实参，或写了名字的名字没有变，内容又相同，就算原样留着，须仍落到同一个形参。具名实参不占位置，数字换一种写法不算改变内容。给名字补上或去掉模块名，指的仍是同一个声明时，也不算改变内容，例如 `f(id(1), rate)` 改成 `f(shop.id(1), shop.rate)`。其余实参由作者按新签名写下，不再核对。改接收者、实参里嵌套的调用或花括号中的代码，都不算改写这个实参。比较时看同一条声明中原有的各处调用，任何一处写过这个实参都算，不按 `#` 标签或相近程度猜测原来是哪一处。

含义变了的旧用法全部列在 `signatures.uses` 中，附所在的声明和草稿中的行列。作者可以改写它们，例如写明实参名，也可以在同批加入 `{"confirm":"shop::price","callers":["shop::sell"]}`，确认 `callers` 中没有改写的旧用法按新签名解释。报告的 `signatures.operations` 给出可以直接提交的确认。接口的方法写作 `m::Score.#interface.score`。确认只免去调用计划的比较，不写进归档，列出的声明须确有需要确认的旧用法。形参纯改名也要确认，仅凭位置和类型相同不能断定是同一个形参。

`around` 和 `replace` 按位置接收实参，选中的调用原有各位须是同一个形参。指向该函数的补丁，以及选中的调用含义已变的补丁，须用 `retarget` 确认，目标可以仍是原来的位置。它和 `confirm` 各管各的，同一处调用可能两者都要。报告中补丁的候选已经带上所需的 `confirm`，提交时要一起写。形参增减还会改变函数体中名字的绑定，与原来引用的声明同名时报告冲突。

独立变更组合和工程合并使用相同的规则。双方都改了同一个声明头时要求确认。一方重新引入了函数或接口，另一方新写的调用、函数值、实现和约束也要确认。只新增形参而函数体和原有形参没有动时，不算改写其中原有的引用。工程合并不接受附加编辑，需要 `confirm` 的草稿要先改写旧用法。见[签名演化](tests/project_signatures.rs)。

工程合并按记号比较双方的改动，文字重复时可以对错位置。例如一侧调换 `f(a: 1, b: 1)` 的两项，另一侧改写其中一个值，值可能接到另一个名字后面，类型检查也发现不了。因此双方都改过的文件还要按语法树核对合并结果。实参以落到的形参对应，与有没有写出名字无关。构造和 `with` 的字段以名字对应，匹配的分支以模式对应，不看绑定的名字和数字的写法。它们写下的次序决定求值和匹配的先后，同样要核对。语句按内容对应，一侧挪了位置、另一侧改过的语句，结果里须有改过的那一份，原来的不再留下。若两边都保留了某条语句的全部副本，合并结果也不能少。几份相同的语句之间没有只出现一次的语句隔开时，改写其中一份与插入一条再删去另一份，写出的原文没有区别。双方都改到这样一段，且按这些读法改动会落到不同的地方，就要求确认。例如三份相同的 `if`，双方都改了中间一份。若一侧在连续的相同语句旁又加了一条同类语句，另一侧改了其中一份，也可能无法区分插入和改写。只有一侧改到这一段，或者各种读法结果相同，例如两份相邻的语句各改一份，照常合并。一处只有一侧改过时，结果须与那一侧相同，否则要求确认。两侧都改写、按结构对应不上的部分，例如一侧在实参外面多包一层调用，再按位置核对：两份原文中的列表以左括号对应，改动须仍在同一项里。分辨不出时要求确认。合并后不能解析也直接报告冲突。见[有标签的项](tests/merge_labels.rs)。

已注册的入口在换版后仍按注册时的签名接收消息。原有形参及其传递方式、结果和可达布局都不变，末尾新增形参的默认值又是字面常量时，投递时按当前版本的常量补齐。其他签名变化返回 `Stale`，需要重新注册。挂起的任务和已存的闭包沿用创建时的版本，仍按原有规则阻止换版。见[两种交付后端](../native/tests/project_signatures.rs)。

补齐实参改变了公开的 Rust 接口 `evolution::Registration::resolve`，直接调用它的宿主需要迁移。它新增末尾的参数 `args: &[Value]`，返回值由 `&str` 改为 `(&str, Cow<[Value]>)`，依次是入口的名字和补齐后的实参。执行时须使用返回的实参，仍传原来的 `args` 会缺少注册以后新增的形参：

```rust
// 原来
let name = entry.resolve(&owner, generation, loaded, release)?;
execute(name, args)?;
// 现在
let (name, args) = entry.resolve(&owner, generation, loaded, release, args)?;
execute(name, &args)?;
```

`resolve` 不检查实参的个数和内容，仍由执行器按当前签名检查。`Invalid` 仍表示入口属于另一个实例。以前签名有任何变化都返回 `Stale`，现在能按上文补齐时正常返回，其他变化仍是 `Stale`。通过 `Instance::register_entry` 和 `Instance::deliver` 使用入口的代码不必改动。

普通函数和方法可以单独删除，包括后来新增的。发布物在原处留下空位，后面的声明不换序号，引入记录记下被删的是哪一条，首次的语法照旧保存，仍决定模块和其余声明的来源。仍在使用它的函数、默认值、登记和补丁须在同一批里改写或删除，否则报告列出它们。改写过的代码若留着原来的写法，而删除后它会指向通配引入、本模块或接口中的另一个声明，也会拒绝，须写明目标。同名函数以后再写进来是一次新的追加。类型、接口和状态不能单独删除。见[删除](tests/project_removal.rs)。

改名只认作者写明的对应：原文写 `was 旧名 fn 新名(…)`，编辑写 `rename`。名字相近或内容相同都不算。派生先单独换名，按基础版的绑定改写全部引用，节点号不变，再在换好名的版本上处理同批的其他编辑，因此改名可以与函数体、签名和字段的修改一起提交，改签名该有的确认一项也不少。同批的结构化编辑仍按基础版的地址书写，新写的代码用新名。引入记录依次保存用过的名字，`impact` 在 `renamed` 中列出新旧地址，不算一删一增。引入清单按原来的绑定改写：`use a.f` 先找模块 `a.f` 和同名的声明形式，引入的是它们时不随函数 `a::f` 改名。声明还在时，它用过的名字不能给同模块的另一个函数，它自己可以改回去。声明删除后，另一个函数可以改用它的名字，后来的模块为旧声明留下的引入记录不指新的这一个。隔着这两步直接比较时，`impact` 把旧声明列在 `removed`，把改名的列在 `renamed`；`changed_revisions` 和依赖路径把让出名字的旧声明写作 `模块::#method.名字`，普通函数也是这样写，两条记录不会合成一项。换名后若会指向局部变量或另一个声明，派生直接拒绝。按旧名登记的入口不跟随改名，投递时返回 `Stale`。见[改名](tests/project_rename.rs)和[两种交付后端的活动实例](../native/tests/project_removal.rs)。

工程合并按声明对应改名前后的函数，一侧改名可以与另一侧修改函数体、签名或选中它的补丁合在一起。一侧删去、重写或改成别的名字，另一侧仍在修改或引用原来的声明时要求确认。原文只留最近一次的旧名，隔了几次改名的整份原文不能当作更早版本的草稿，应从较新的一侧合并。多代连续演化见[跨阶段测试](tests/project_evolution.rs)和[三条执行路径](../native/tests/project_evolution.rs)。

同模块的新方法与字段同名时，字段的编辑地址改为 `#member` 形式。两版之间的来源、修订、影响范围和迁移检查按声明对应，不按地址字符串对应，因此这种新增不算替换字段。引入记录和外调重放摘要沿用追加方法之前的地址。补丁原来的写法改指方法时，冲突报告以 `"kind":"shadowed"` 列出重选该字段的 `retarget`。

首次通过 `use` 引入新的标准库模块时，`change` 会递归解析依赖，把模块的结构化语法连同新增模块一起写入变更。已安装或本批显式提供的同名模块优先。`change` 把文本 `add` 转为带来源路径的 `module`，把文本 `revise` 转为带相对节点号和状态类型参数的结构化块。旧工具留下的文本变更仍需带文本前端的工具重放。`derive` 不会从接收方工具链补入另一版标准库。可移植性用例见 [release_dependencies](tests/release_dependencies.rs)。

几份独立变更首次引入同一个库时，`compose_changes` 及 `preview_batch` 按第一次出现的位置共享随附依赖。各份的 `module` 必须都带 `"dependency":true`，且结构化内容与来源路径逐项相同。自动随附的库由 `change` 加上这项标记。自行分发的库也可按此方式随变更提供。变更还须包含至少一项实际编辑。未标记的同名声明、内容或路径不一致的依赖、重复变更都按冲突处理。见[组合依赖和反例](tests/release_dependencies.rs)和[程序内合并](../native/tests/self_edit.rs)。

同一编辑数组可包含 `{"add":"模块源码"}`、`{"module":语法树}` 和 `{"remove":"模块名"}`。`{"remove":"模块::函数"}` 只删除一个没有别处使用的普通函数或方法，`{"rename":"模块::旧名","to":"模块::新名"}` 改名并按绑定改写全部引用，两者都不改变模块内其他声明的来源。扩展模块可单独撤回。基础模块只能在同批用同名 `module` 或 `add` 整体替换，保留基础模块顺序。新包的来源按新定义计算。依赖该包的选择器可以逐组用 `retarget` 确认，其他仍引用旧包的下游须显式重交。只修改定义体并延续原身份时使用 `revise`。见 [base_replacement](tests/base_replacement.rs)。

修订当前体并移除原依赖可以同时进行。旧引用还在使用时，撤销并同名重建该包会发生冲突。最初的绑定以来源摘要保存，已经不再使用的包无需随发布物分发。Rust 接口见 `faux_pipeline::release`。发布格式目前使用项目内部 AST 编码，读取时会重新检查完整语法图，不读取来源路径。仅使用普通格式 1 模块目录时不包含上述语法图。

## 给活动实例迁移数据

`release derive` 只派生程序版本。要沿用活数据，给 `Instance::prepare_change` 传入基础发布物、已绑定的变更、目标修订和一组 `Migration` 操作，检查计划后再调用 `adopt`。原生宿主和 `std.program.request_migration` 接收同样的 JSON 迁移数组。见[逐个换算传感器读数](../examples/evolving/sensors.md)与[累计和迁移](../examples/evolving/README.md#从累计和改为统计中位数)。

| 操作 | 数据与身份 |
| --- | --- |
| `{"relocate":["旧声明","新声明"]}` | 指明根、组件类型或普通记录声明的一对一对应。递归迁移兼容字段，保留未被删除的位置见证。 |
| `{"relocateField":["旧布局","旧字段","新字段"]}` | 将每份旧值和活位置迁往对应类型的唯一新字段，记录或组件同时改名时仍填写旧布局。 |
| `{"convert":["旧声明","新声明","候选版本的函数"]}` | 一元纯函数按值读旧布局，按目标布局返回。组件按每次实际安装分别转换。旧位置失效。 |
| `{"discard":"旧声明"}` | 明确丢弃已撤下的根或该类型的全部组件。实体本身保留。 |
| `{"discardField":["旧布局","字段"]}` | 丢弃被移除字段的数据。 |
| `{"initialize":"目标根"}` | 明确从目标模块的初值开始，放弃这个根的旧数据和位置。 |

组件安装与模块根不能互换。同一源或目标有多份映射会阻塞采用。仍有活动借用或可达旧闭包时，须先释放、解绑或显式处置对应数据。转换函数故障时，全部候选写入作废，旧状态和发布代次不变。

预演、试验分支和正式采用各自用旧数据的副本执行 `convert`。旧布局和转换参数都不能含 `unique struct`，包括空数组的元素、表键和未选中的枚举分支。违反时在执行任何转换前返回 `Blocked`。普通记录可以用同形的 `own` 参数接收。

把根和记录一起移到新模块时，分别给每个改名的声明写一条 `relocate`。例如根从 `source::data` 移到 `target::store`，类型从 `[source::Point]` 改成 `[target::Sample]`，需同时指定 `["source::data","target::store"]` 和 `["source::Point","target::Sample"]`。数组、可选值、元组和表值按元素类型递归核对。即使表为空，也不能借此更换键类型。

`relocate` 保留对应记录的所有权约定。替换同名模块时，普通记录与 `unique struct` 不能直接互换。若要放弃旧数据，可以对目标根显式使用 `initialize`，原有位置随之失效。

[字段改名](../native/tests/field_migration.rs)要求旧名在目标布局中已删除、新名在源布局中不存在，并且没有同时丢弃该旧字段。对应按迁移前后的布局生效，作用于记录、数组元素、表值、组件和已提交事件。只把组件从一个类型迁到另一个类型时，另存的同型普通值和其中的闭包仍按各自布局处理。字符串键不随字段改名。若字段属于表键的布局，需显式转换或重建对应的根。

泛型状态按[每个具体根](../native/tests/generic_migration.rs)核对模板、实参和关联类型投影结果的来源。对模板、实参类型、接口或选中的实现执行 `inspect`，`stateRoots` 列出相关的具体根。每个根的 `projections` 中，`requiresNoExact` 表示当前选择依赖于没有更具体的实现。换用特化实现可能改变表值类型，即使表是空的也要显式迁移。

持久的 `Id<注册表>` 值按规范键核对[实际执行的登记](../native/tests/registry_migration.rs)，包括动态生成的键。普通保留和 `convert` 都检查实际值中的编号，包括复合表键和[各个组件](../native/tests/component_migration.rs)的字段。允许从登记表末尾增减无关条目。删除仍在使用的键或同名重建登记时，在执行任何转换前返回 `Blocked`，避免把旧编号传给新登记。可先用旧程序移除这些引用，或显式重建对应的根。

参考和原生宿主可以调用 `adopt_cancellable(&plan, || stop.load(Ordering::Acquire))`。实例在迁移每个根和实体之前、最终发布之前检查停止标志。收到取消时返回 `Error::Cancelled`，保留旧状态、句柄和代次。正在执行的单次纯函数按原预算完成，取消不会中断机器栈。排空接口 `drain_and_adopt` 也会在这些位置核对截止时间，超时报告阻塞并恢复接纳新工作。

## 修订函数体或子句体

`revise` 在原词法环境中替换完整的块。函数签名、类型、状态根和子句的参数保持原样，外部实现不可修改。同一批可以修订多个体。新发布物保留初次引入时的语法和绑定来源，重复修订不累计旧版本。

`inspect` 的 `introducedBody` 保留函数或子句最初的块，`editableBody` 是当前块。`anonymous` 列出其中直接创建的匿名函数身份。把该身份传给 `revise`，可以保留参数、外层和同级匿名函数，只修订选中的体。移入的体会重新检查捕获。一次变更不能同时替换外层和其中的匿名函数，因为替换整个块会重新引入块内的匿名函数。[程序内修订测试](../native/tests/closure_revision.rs)展示了宿主仍持有旧闭包时申请被阻塞，释放后可重新申请。

`impact` 用 `reintroduced` 单列同名异源的定义与成员，`changed` 比较类型化定义内容。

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

输出为 7。对比修订前的 `inspect`，`origin` 保持原值，`revision` 改变。旧子句要从原有调用移到新位置时，用 `targets` 把依赖它的子句明确对应到新块里的标签或表达式编号。若旧目标丢失、选择不唯一或调用绑定改变，缺少明确对应时整批失败。也可以在同一批撤销旧子句所在的扩展。程序内的 `std.program.build_change` 接受相同的编辑数组文本。

要把已有子句移到另一个定义，用 `retarget` 明确指定目标和位置，入口也要写出 `$entry`。下面从 `pab` 撤下规则，把原来只给规则内一次调用加 3 的通知改到每次解码的入口。

```sh
cat > "$out/move" <<'JSON'
[
  {"remove":"rule"},
  {"retarget":"correction::premium","target":"service::decode","key":"$entry"}
]
JSON
"$tool" release change "$out/pab" "$out/move-change" "$out/move"
"$tool" release derive "$out/pab" "$out/moved" "$out/move-change"
"$tool" release reference "$out/moved" service::receive '["one"]'
"$tool" release inspect "$out/moved" correction::premium
```

输出为 4。`editableTarget` 是当前位置。`introducedSelector`、`introducedTarget` 和 `introducedTargetOrigin` 分别是原选择器语法、原位置和原目标来源。旧格式若未记录换位前的执行键且选择器已变，`introducedTarget` 返回 `null`。同一补丁的多条通知共用一个选择器，指定其中任意一条都会移动整组。通知保留自己的来源、顺序约束和体内的子句。编译时重新核对捕获、参数和 `next`，撤下的模块不能留有其他引用。见[跨声明换位与反例](tests/retarget.rs)和[程序内申请与重新发布](../native/tests/retarget.rs)。

要先查看撤下模块后有哪些子句失去目标，可只提交撤销操作做预检。

```sh
printf '%s\n' '[{"remove":"rule"}]' > "$out/drop"
"$tool" release preview "$out/pab" "$out/drop"
```

在冲突报告中，`selectors` 内 `kind` 为 `removed` 的项列出失去目标的子句，`chain` 给出被撤下的目标链。工具沿这条链找到尚存的目标，列出这个位置。原子句作用于调用时，还会列出同一体内相同求值阶段的调用。这里得到 `service::decode` 的 `$entry`。只撤销普通函数时没有更上层的目标，候选为空。可以自己给出其他 `retarget`。每项的 `operation` 可以追加到原编辑数组，整批检查通过的项另带绑定基础版本的 `change`。多个子句同时失去目标时，查看 `combinations`。仅预检不会采用任何变更。

同批撤下旧包并交回同名新包时，预检还会检查原名称和键，并在新包的同名定义内列出相似位置。原位置在某个形参的默认值、成员默认值或通知条件中时，搜索相应的默认值或条件。同一调用拆成两个时，[运行中的程序](../native/tests/retarget.rs)可以从候选中选择其中一个。比较选择器与候选的 `targetOrigin` 可以看到两次引入的区别。名称和键相同但来源改变时，仍须显式提交 `retarget`。采用后子句自己的 `origin` 保持，`revision` 和 `editableTargetOrigin` 反映新绑定。确认一条选择器不影响同包的普通调用、其他选择器、条件引用和顺序约束。若还要修订这一组的通知体，须与 `retarget` 放在同一变更中检查。独立修订用原目标检查了 `host` 和 `next`，不能直接与换目标的变更合并。

`body` 也可直接接受 `inspect` 返回的 `editableBody` 对象。这包含块的语法树和按表达式编号索引的状态类型实参。可以修改树中的值，或从其他程序取出一个块移植到此处。块内编号必须唯一，装入时会分配新的文件内编号。块内自由名字在目标声明的环境中解析，原实例的变量值和资源不会随块转移。常量和标量调整的表达式以块表示。外部声明和没有独立语法块的派生声明的 `editableBody` 为空。

## 修订顶层登记值

注册表的 `registrations` 列出每条登记的 `owner` 和 `valueOwner`。前者执行登记，后者计算值。对 `define Items.book = Item { price: 3 }` 这样的具名登记，后者是编译器生成的无参函数。对 `define Items["book"] = Item { price: 3 }` 这样的文本键登记，二者是同一声明。

用 `valueOwner` 返回的完整身份读取 `editableBody` 或发起 `revise`。修改值会保留原注册表、键和身份。具名登记还可在表达式内部使用子句。声明形式展开出的登记没有独立的源码表达式。带块的声明可以按回调身份修订块和形参默认值。见[登记值、匿名函数和同名注册表](tests/form_revision.rs)。

对声明形式产生的具名登记，检查 `valueOwner` 的 `formArguments`。实参按源码顺序从 0 编号，缺席的可选项仍占一位。每项列出位置 `index`、子句名 `clause`、可选标记 `optional`、源节点号 `argument`、原表达式 `introducedBody` 和当前表达式 `editableBody`。例如 `{"revise":"tax::$Invoices.regular","formArgument":2,"body":"{ one(12) }"}` 只改第三个实参。实际执行位置的 `sites` 也标记 `formArgument`。把同一标签挪到另一个实参时，原位置上的子句须通过 `targets` 确认对应。

实参里的匿名函数可沿 `anonymous` 查询和修订。函数的 `origin.formArgument` 指向它所在的实参。同时修改一个实参和其中的匿名函数会报告重叠。可以在同一批修改其他实参和这个匿名函数，见[运行中重用登记表达式，改写回调后再次发布](../native/tests/form_revision.rs)。

查询 `模块::*` 时，`forms` 列出本模块定义的声明形式、注册表、记录、子句到字段的对应和全部应用位置 `uses`。`formApplications` 列出本模块使用的形式和登记。展开为普通函数和登记后，模块的 `bindings` 仍包含声明形式的来源。撤下并同名重建一个形式所在的模块时，仍使用它的模块必须一起重交。运行中的程序也可这样更新，见[改动登记写入的字段](../native/tests/form_revision.rs)。

对 `item checkout after optional login` 这样的声明，检查表、登记、取值函数或回调的 `registryChecks`，可以看到每个可选参数的原文路径 `reference`、源节点号 `argument`、查找的 `registry` 和 `entry`，还有本版是否命中 `present`。缺席时这项仍可查。`form/编号` 表示展开前的参数，不能直接用作补丁的执行位置。调度器接管登记时，`owner` 和 `valueOwner` 指向相应的阶段或函数。

指向注册表记录的声明形式也能使用 `extend` 引入的字段。字段内的 `Id<表>` 按字段声明处解析。查询形式的 `fields` 时，`provider` 指出字段来自哪个模块，`registry` 指出编号对应哪张表。即便还没有应用，撤换提供字段的包也需要重交引用它的声明形式。见[扩展字段、可选条目和回调](tests/extended_forms.rs)及[重发后再次编辑登记实参](../native/tests/extended_forms.rs)。

`optional` 后写登记路径。除了条目名或表限定名，还能用贡献模块限定。引入 `use routes.london` 后，`optional london.first` 和 `optional routes.london.first` 都只接受这个模块在对应表中提供的 `first`。指定其他注册表时，即使目标缺席也会报错。要在求值时调用返回编号的函数，直接写 `get()`。登记实参和形参默认值里的 `Items.other?` 也列入 `registryChecks`。改为探测另一个条目时，已有子句需要明确对应。

## 修订状态初值

`{"revise":"config::count","body":"{ part(6) }"}` 在状态声明所在的模块重新检查初值。显式初值可移植为结构化块。状态根的 `= default` 在 `editableBody` 和 `introducedBody` 中用 `{"default":true}` 表示。把这个对象交给 `revise` 或 `std.program.revise_definition`，就能恢复按当前类型和字段默认值初始化的规则。

已有实例默认保留状态和位置。只有新实例或迁移中明确指定 `{"initialize":"config::count"}` 的根使用修订后的初值。见[状态初值与子句测试](tests/initial_clauses.rs)。

查询状态根的 `uses` 时，值读取与赋值位置分别列出。例如 `bill::count` 在 `bill::shown` 中的一次读取用 `e7$read` 这样的键表示。按 `owner` 和 `key` 添加子句可以只改变该处读到的值。把同一标签改到另一个状态根或改用其他类型实参，须明确确认对应。见[读取与写入](../native/tests/initializer_revision.rs)。

## 修订形参默认值

`inspect` 的 `defaultArguments` 按形参名列出表达式的类型图根、`editableBody`、`introducedBody` 和省略该实参的直接调用 `uses`。在定义的 `sites` 中，`defaultParameter` 标明表达式属于哪个默认值。默认值里的调用可以按标签、节点键或 `at call` 选择。被省略的实参按声明顺序求值，能读取已绑定的前序参数。

`{"revise":"price::bill","parameter":"c","body":"{ b*2 }"}` 只修改已有默认值。它可以和其他形参、函数体修订一起提交。改动不会把必填参数变成可选参数。若同一调用标签移到另一形参的默认值里，原有子句需要通过 `targets` 指明对应。见[默认参数和闭包](tests/default_arguments.rs)和[程序内修订与全量原生差分](../native/tests/default_arguments.rs)。

## 检查候选对应

`release preview 版本 编辑文件 [模块::定义]` 只读。成功时输出 `version`、`change`、`impact` 和 `candidate`。指定名称时，`candidate` 是候选定义，省略时是候选目录。预检同时检查参考装载。派生失败时输出 `version` 和 `error`，可重绑的位置列于 `selectors`。同一个失败报告可从 LSP 的 `faux.preview` 响应 `error.data`、程序内的 `build_change` 或 `revise_definition` 取得。

`selectors` 列出修订体上依然存在的内部选择器，以及子句和目标的来源、原位置和候选位置。预检从新体中查找同类语法位置，保留整表达式调用的 `$expr` 后缀。单项候选的 `valid` 表示只改这一个补丁组的对应，整个编辑数组能否通过检查。若还有另一处冲突，单项可能全为假，原因在各候选的 `error`。无可列出的对应时数组为空。检查通过也不自动决定作者的意图。

多组选择器同时失效且没有可行的单项时，预检会保留已指定的 `targets`，尝试同时对应其余位置。`combinations` 只列出检查通过且在已检查方案中所需确认最少的组合。各项的 `choices` 给出子句、目标键、捕获和引用，`target` 是候选版本。作者选中后可将这一项的 `change` 直接交给 `request_adoption`。自动搜索最多检查 64 个组合。`combinationSearch.checked` 是已检查数，`truncated` 为真时还有未检查的组合。可以先指定部分 `targets` 再次预检。显式提交完整对应不受这个上限影响。见[程序选择组合并拒绝旧报告](../native/tests/rebinding.rs)。

对单项候选，把它的 `targets` 放入 `edit` 指定下标的修订，再次预检。选择只能用于同一基础版本和相同编辑顺序，重新编号会影响未命名表达式。见[服务内的选择示例](../examples/evolving/rebind.md)和[LSP 交互测试](tests/release_lsp.rs)。

## 字段、来源和写入者

同一个类型允许字段与方法同名。例如 `row.n` 读字段，`row.n()` 调用方法。在查询与结构化编辑中，方法保留声明名 `cart::Row.n`，重名字段用 `cart::Row.#member.n`。变体与方法重名时也按此规则区分。没有重名时，成员地址仍为 `模块::类型.成员`。程序可以从类型查询的 `members` 取得实际地址。源码的 `on` 目标可用 [`cart.Row.#member.n` 或 `cart.#method.Row.n`](../docs/src/mods/patches.md) 显式选择。见[同名成员的修订、来源与观察](tests/member_names.rs)和[运行中的程序区分字段与方法](../native/tests/member_names.rs)。

字段的默认值和变体已有的回退表达式也有 `editableBody` 和 `introducedBody`。例如 `{"revise":"inventory::Item.margin","body":"{ 2 }"}` 修订默认值，`{"revise":"inventory::Grade.Beta","body":"{ Grade.Plus(x * 2) }"}` 在原扩展包中使用变体负载 `x`。修订不改变字段类型或变体的负载。换版会保留已构造对象中的现有值，以后的构造使用新默认值。回退的每个出口仍须直接构造较早的变体。

常量、状态显式初值、字段默认值即使已折叠为一个值，查询 `sites` 仍能取得各个子表达式。程序可用该处的 `key` 修改一个字面量。重发后新实例按新的初值初始化，原实例保留旧对象和状态。见[已折叠初值](tests/folded_sites.rs)和[程序内查询与采用](../native/tests/extension_bindings.rs)。

构造记录时省略的默认字段列在该位置的 `fieldDefaults`，字段的 `defaultUses` 可反查这些构造。它们随当前版本的字段集合改变。显式读取、写入、构造和模式匹配则按扩展成员的贡献包记录绑定。撤下一个贡献包并用另一个包提供同名成员时，原有使用方须去掉相关引用或一起重交。仅省略该字段的构造无需重交。见[扩展成员绑定](tests/extension_bindings.rs)。

记录中的必填字段用 `{"required":true}` 表示。可以给它添加类型正确的纯默认值，也可以把这个对象交给 `revise` 或 `revise_definition` 恢复必填。恢复时所有构造都须显式提供该字段，仍在默认值内的子句须同时撤下。扩展增加的字段必须保留默认值。

字段默认值中的调用可独立修改。例如 `patch tip on quote.Item.margin at call rate { around(n) { next(n)+3 } }`。查询 `quote::rate` 的 `uses` 返回字段名和调用键，结构化编辑可以直接使用。修改已有调用的位置时，用该字段修订的 `targets` 确认对应。见[原始字段、扩展字段和回调](tests/member_revision.rs)及[运行中的程序修改默认值](../native/tests/member_revision.rs)。

对于 `extend Grade { Beta(x:i32) else Grade.Plus(level(x)) }`，可用 `patch tip on inventory.Grade.Beta at call level { around(n) { next(n)+host.x } }` 修改这一次调用。`host.x` 取该变体的负载。回退体中的 `return` 只结束本次回退，匹配继续尝试返回的变体。编译和装载都会复核各层通知的出口与效果，包围出口的通知可以原样交回 `next()`。参见[独立子句的跨版装载](tests/capture_rebinding.rs)。

查询子句时，`editableTarget` 给出目标定义的 `owner` 和 `key`。字段默认值和变体回退里的调用用成员全名表示。全速内联和现场帧的源码位置也能按这个名称查到 `origin`，执行图中的原始键保留在 `site`。在形参的 `defaultArguments` 里，两种成员对该实参的省略都会计入 `uses`。

查询 `stock::Row.qty` 的 `uses` 时，读取 `row.qty` 和读取临时记录的 `fresh().qty` 都返回值表达式的键。对其中一处增加子句只会修改这一次读取。若把 `#rate row.qty` 改为 `#rate row.cost`，即使两个字段类型相同，也要先确认已有子句的新目标。静态关闭的子句仍列在 `uses` 里，`writers.possible` 按当前执行图列出写入者。见[字段查询和重选](tests/field_query.rs)。

`impact.members` 按 `added`、`removed`、`changed` 分列成员变化。默认表达式和回退体的语义位置与反向引用分别见对应定义的 `sites` 和 `uses`。可运行示例见 [发布物编辑测试](tests/member_revision.rs) 和 [原生自修订测试](../native/tests/member_revision.rs)。

`inspect` 同样接受 `模块::记录.字段` 和 `模块::枚举.变体`。`origin` 记引入包、位置与传递依赖来源，扩展字段指向引入它的扩展。`implementations` 列出全速与开放两种优化形依赖该成员或其布局的前提。`through` 表示被内联的区域。如果无法获得优化形，`unavailable` 会说明原因。

```sh
"$tool" release pack "$out/panel" examples/evolving/panel.fox
"$tool" release append "$out/panel" "$out/ui" examples/evolving/inspector.fox
"$tool" release inspect "$out/ui" panel::State.width
"$tool" release observe "$out/ui" panel::edit '["abc"]' > "$out/record"
"$tool" release inspect "$out/ui" panel::State.input "$out/record"
```

`writers.possible` 从赋值和投影反查，也包括替换外层记录、装卸组件和销毁对象的位置。`writers.unknown` 保留别名、可写参数、外调、间接调用和闭包环境等未知范围。`writers.observed` 无记录时为 `null`。示例记录中只有 `panel::edit` 写入输入框。

`release observe` 在独立参考实例的初值上执行一次公开的按值函数或任务。参数和结果须能脱离原实例传送，布局中的闭包、帧快照和存档票不符合这个要求。公开入口内部仍可调用私有函数和闭包。故障时不导出记录，挂起时不继续推进。跨版本记录会被拒绝。

观察会记录持久位置赋值，按实际分支和元素追踪替换、加入和移除。重装组件时旧安装和新安装各有一条，位置见证不同。枚举用声明中的变体名寻址，现场观察只给出提交前后的差异，变体存在时附负载，无负载用 `{}`。具体见[字段测试](tests/field_query.rs)和[现场对照](../native/tests/live_observe.rs)。

表键和集合元素中的字段只能随整个键加入或撤下。静态候选和离线观察用 `kind: "membership"` 标记这些变化。同一次操作还写了同名的表值字段时标为 `valueAndMembership`。离线记录的 `membership` 数组列出该位置的 `remove`、`insert`。整值替换会撤下旧内容并加入新内容。只改已有键的表值、重复插入集合元素或移除不存在的键，都不会记作键变化。旧观察缺少 `keyMembership`，或有键无法还原时，`writers.unknown` 标明 `unobservedMembership`。

现场路径用 `{"key":"规范键名"}` 进入键本身，用原有字符串进入对应的表值。例如查询 `Map<Label,Label>` 中的 `Label.code`，新增条目时两条路径分别记录键的加入和表值写入。现场仅比较提交前后的位置，同一段内加入又移除的键只出现在离线记录里。见[键与表值对照](tests/field_query.rs)。

每次现场采样最多保留 1,024 个匹配位置。相邻两次中有一次超过上限时，该段标记 `truncated`。只有上一次采样完整，才能确认新位置是本次加入的。只有本次采样完整，才能确认旧位置已撤下。后续完整采样恢复正常比较，整次观察仍保留 `locationLimit` 和截断标记。

## 在发布物中查原文

需要[完整源码工程](../examples/evolving/project_cli.md)时，用 `release project build` 编制。接上面的 `tool` 和 `out`，从仓库根目录执行。

```sh
"$tool" release project build "$out/store" examples/evolving service.fox --mods rule.fox correction.fox
"$tool" release project inspect "$out/store"
"$tool" release project export "$out/store" "$out/full.json"
"$tool" release inspect "$out/full.json" rule::weight
"$tool" release inspect "$out/full.json" correction::premium
```

`rule::weight` 的 `projectSource` 指向声明。它的 `uses[0].projectSource` 和 `correction::premium` 的 `targetSource` 都指向 `rule.fox` 里的 `weight(1)`。读取 `path` 对应文件的 UTF-8 原始字节，从 `range.start` 取到 `range.end` 之前。移动文件、修改注释或换行后，程序版本 `version` 可以不变，字节区间须按新的 `projectRevision` 重新查询。子句的 `clauseRange` 指向对应通知，`selectorRange` 包含 `at`。

完整归档的 `Release::decode` 在启动时读取和核验内嵌工程。有文本前端时重建对应表，无文本接收端核对发布记录、内容摘要和模块对应。核验后只保留工程头和规范字节。普通调用、版本核对和原样导出不展开文件表，首次查原文、定位故障或编辑时才展开。编辑还会按需解析原文，归档本身不依赖磁盘工作副本。

`compile_project`、`decode_project` 和编辑产生的新工程保留已解析的语法和范围。同一份工程的多次修改共享字节完全相同的输入。路径变动不会触发重新解析。依赖或源码发生变化时重新核对来源、绑定与整批类型。仅从源码归档重建时仍会读取并检查全部源文件。见[按需展开](src/release/project/packed.rs)和[输入复用与释放](src/release/project/input.rs)。

工程索引按文件列出 `definitions` 和词法绑定 `lexical`。局部使用可按 `binderRange` 找到绑定。定义查询的 `lexicalUses` 包含签名里的类型引用等位置。省略的类型（如方法形参 `self` 的隐含类型）占空区间。给调用添加子句时，使用 `uses` 的 `owner` 和 `key`。没有独立原文的合成声明或执行节点列在 `unmapped`，外调声明的 `external` 只描述接口与效果。见[原文区间、使用位置与重绑预检](tests/project_query.rs)。

补丁的 `order` 按原文列出先后约束。每项的 `projectSource` 从 `before` 或 `after` 开始。缺失的可选目标仍保留区间，`bound` 为 `false`。检查字段写入者时，`writers.possible` 和参考执行的 `writers.observed.writes` 也给出能定位的原文。

处理运行故障时，给 `Error::diagnostic_at` 传入执行该工作的发布物。附带工程时，返回的 `fault` 带有 `version` 和 `projectRevision`。有原文的节点还给出 `origin`、`projectSource` 以及区间开头的 `line` 和 `column`，行和 Unicode 字符列均从 1 开始。试验分支的故障要查分支自己的工程。`Loaded::resolve_fault_info` 与导出的 `FaultMap` 使用同一份工程定位，`dump_fault` 同时保留用于跨后端比较的 `semanticSite`。见[故障表重开](tests/project_fault.rs)和[试验分支与现场对照](../native/tests/project_cli.rs)。

## 编辑器查询与预检

在 LSP 客户端配置 `faux-pipeline release lsp 发布物路径`，例如 `"$tool" release lsp "$out/pab"`。该进程通过标准输入输出接收 LSP 消息。每条消息使用以字节计数的 `Content-Length` 和 UTF-8 JSON。初始化响应的 `executeCommandProvider` 列出可用命令。

通过 `workspace/executeCommand` 先发 `{"command":"faux.program","arguments":[]}` 取得版本和目录。其余命令的 `arguments` 是只含一个对象的数组。对象带上刚取得的 `version` 和下表中的字段。若目录返回 `projectRevision`，也须一并带上。

| 命令 | 参数 | 返回 |
| --- | --- | --- |
| `faux.project` | 无额外参数 | 随附工程的文件、来源、绑定和区间 |
| `faux.inspect` | `name`，查字段时可附 `observation` | 同 `release inspect`，观察来自同版本的 `release observe` |
| `faux.frames` | `region` | 同 `release frames`，含内联调用位置和生效子句 |
| `faux.preview` | `edits`，可选 `name` | 检查派生与参考装载，返回 `change`、`impact` 和候选的 `inspect` 结果 `candidate`。附带工程时另有 `targetProjectRevision` 和完整文件差异 `projectDiff` |

下面是一条请求的 JSON 正文。发送前把 `version` 换成目录给出的实际值。

```json
{
  "jsonrpc": "2.0",
  "id": 2,
  "method": "workspace/executeCommand",
  "params": {
    "command": "faux.preview",
    "arguments": [{
      "version": "版本",
      "name": "policy::increase",
      "edits": [{"patch":"policy::increase","target":"rule::weight","op":"add","value":1}]
    }]
  }
}
```

服务只读，每个命令重新装入该路径的发布物。若程序版本或工程修订已变化，旧查询返回 `-32801`，`error.data` 给出当前 `version` 和可选的 `projectRevision`。候选不合法返回 `-32803`。把成功响应的 `result.change` 作为文件交给 `release derive` 可发布候选。预检没有访问运行实例，活动工作、状态迁移和后端可用性由实例采用流程检查。

可用 `cargo test --locked --offline --manifest-path pipeline/Cargo.toml --test release_lsp` 重跑真实子进程交互。
