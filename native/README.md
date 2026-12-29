# LLVM 原生后端（`native/`）

`faux-native` 把执行形降级为 LLVM IR 和原生区域，生成选版前提。应用通过 `delivery::Executable` 构建或装入完整发布物，通过 `delivery::Instance` 调用和采用新版本。`regionlab/` 复用代码生成器测算区域切分和版本体积。

## 活实例与换版

`faux-live` 可以运行、检查、预演和采用变更，导出新发布物，或从排空后的检查点恢复。见[程序自己发起更新](../examples/evolving/self_edit.md)、[按已安装组件迁移与回滚](../examples/evolving/sensors.md)和[迁移操作表](../pipeline/README.md#给活动实例迁移数据)。

随应用交付[源码工程](../examples/evolving/project_cli.md)时，编辑器用 `Instance::prepare_project` 或 `prepare_project_async` 提交签出时的基础发布物、候选和迁移。实例核对程序版本和工程修订，只改注释也会使旧草稿过期。普通 `prepare` 和 `prepare_async` 同样要求工程候选是当前快照或其直接派生。宿主明确选择完整归档跨版、回退或脱离工程时，用 `prepare_release` 或 `prepare_release_async`。参考实例提供同名同步接口。各入口在采用时仍核对目标实例、代次和预演依赖，检查点恢复也核对原工程修订。见[工程版本与实例测试](tests/project_lifetime.rs)。

动态装载的实例和派生版本共用一份只读基础镜像文件。即使编译缓存已被清理，或者原目录已切换版本，仍可用 `Executable::export` 写出独立副本。目标目录中同名镜像必须是内容一致的普通文件，冲突时保留已有清单。静态链接的应用单独保存定义，重开时仍用原应用内的镜像。见[导出测试](tests/export_lifetime.rs)。

较早的 `AotModule` 接口也按内容给动态库命名，以便同一进程同时使用新旧两版。用 `bundle.json` 的 `library_file` 找到当前库。已有清单里的旧文件名仍可读取。新镜像先写好再切换清单，导出不会删除目录中其他版本的文件。见[连续发布测试](tests/bundle_lifetime.rs)。

入口按模块声明区分域。表现模块不需要注册系统也能由宿主独立调用，调用时使用只读事务，输入和可见事件为空，不推进帧。发生故障时丢弃该调用发出的请求。已通过检查的内部调用使用被调方的冻结入口，保留继承计量。旧版按系统推断域的目录在选版副本上按原发布物纠正，原文件保持不变。[域与交付测试](tests/view_domains.rs)还在 CPU 上验证了 `gpu` 域的无世界整数函数，未测试 GPU 设备执行。

活实例用 `take_saves()` 领取已经提交的 `std.shell.write_save` 请求。`faux-live` 自动领取，在产生请求的回复里附加 `saves` 数组，字段见 [宿主协议](../runtime/host/README.md)。宿主按请求自行写入，命令行不会替应用选择目录。存档和实例检查点用途不同，后者还核对执行身份，记录程序请求结果、代次和提交计数。

`Instance::handle` 和 `component_handle` 返回可在线程间传递的逻辑句柄。让原实例用 `resolve` 读取，每次都复核根和路径。非原实例返回 `Invalid`，位置已经失效则返回 `Stale`。同一对象的兼容换版可以重绑句柄。若宿主工作期间需要固定布局，先用 `borrow_handle(&handle, origin)` 获取租约。最后一份租约释放前，换版与检查点都会报告借用者及当前路径。租约不锁定业务写入，也不提供裸地址。见[跨线程取消、借用与重绑测试](tests/live_data.rs)。

### 从另一台机器的发布目录取回定义

`faux-live inspect`、`project`、`archive` 和 `republish` 直接读取 `release.json`，重新检查当前定义图、绑定和类型。它们无需启动原程序、装入原平台的库或生成原版的 JIT 增量。执行前仍用 `report` 或 `run` 校验目标平台、镜像和实现前提。构建新的原生镜像需要本机编译工具。

```sh
faux-live inspect app
faux-live archive app current.json
faux-pipeline release edit current.json next.json edits.json
faux-live import updated next.json
faux-live report updated
```

归档保留定义、来源和可选的源码工程。若附有工程，`faux-live project app draft` 可以签出可编辑副本。`import` 使用默认运行配置。直接用 `faux-live republish app rebuilt` 会保留原目录里的预算、燃料和深度配置，在本机为当前版生成全套 AOT。两条路径都不包含运行数据。见[脱离原目标平台的测试](tests/offline.rs)。

### 同步递归与旧制品

两种交付配置都为调用环中的原生函数生成恢复点。子调用和返回沿同一工作栈执行。同步交回结果不构成任务挂起，也不增加一次 JIT 入口计数。包装层和它的 `next` 共享激活，新的普通调用独立计量。若修改让原本无环的入口进入调用环，缺少恢复点的候选会失效。拆环后仍可复用带恢复点的实现。

v10 目录记录哪些原生入口保存逻辑调用帧。v8、v9 的无环代码可以继续执行。旧基础发布物自身包含无恢复点的递归入口时，装载器会报告需要重建的入口。对带有 `release.json` 的目录使用上面的 `republish` 命令。只有固定执行计划和 `bundle.json` 的旧制品需要从构建输入重新生成。见[递归](tests/recursion.rs)、[跨层恢复](tests/recursive_layers.rs)和[燃料](tests/recursive_meter.rs)测试。

### 从原生候选查到修订

`report` 和 `prepare` 的交付报告中，`baseline` 标识基础机器码的原始版本，`version` 标识本次选择的目标版本。落选记录的 `fact` 给出不再成立的前提，`changes` 列出装载器记录的织入与后端事实变化。

即使没有旧候选落选，`revisions` 也列出相对基础版本新增、变动和撤下的定义。可以只新增一个函数，下一版再单独改它的函数体，两次报告都有当前修订号。只在原始版本和目标版本之间比较，不保留中间程序。

`reused_jit` 中每个入口的生成版本可查 `reused_from`。运行中的 Faux 可经 `std.program.inspect_frames` 查询，命令行用 `frames`。交付实例的 `version` 是工作采用的语义版本，`implementationVersion` 是产生该入口实现的版本。复用 AOT 时为基础版本，复用 JIT 时为对应批次最初的版本。新增 JIT 和解释指令在本版生成。重启重建 JIT 时，来源随实际生成的批次更新。这个字段也出现在字段查询的 `selectedImplementations.entries` 中。见[三次后台准备、重开和再发布](tests/revision_report.rs)。

进程内的任一发布线程重新打开独立目录时，装载器先验证每份基础镜像与入口目录、执行上限和目标平台的绑定。绑定相同的 JIT 实例可以复用仍有引用且通过本版前提检查的批次。每个实例用自己的调用表连接 AOT 入口。最后一个使用者离开后批次释放，最后一份基础镜像释放时移除对应的弱索引。[独立线程重开](tests/shared_reload.rs)后，即使最先采用该批次的实例已经销毁，其他使用者仍能调用并继续编辑。各自的状态、调用表和回调留在本实例。新进程按需重建。

若存在对应的声明或字段修订，用 `rejected[i].revision_source` 查 `revision_paths`。静态路径从前提涉及的声明出发，末项是 `revisions` 中的键。每项有前后两份引入来源和修订号，与 `inspect` 的口径相同。新增项没有前值，撤下项没有后值。每条路径只使用同一版本的绑定，可以包含其他相关修订。不能据此推断该路径被执行过，或其中每个修订都单独足以使候选失效。没有可确认的路径时省略该键。

## 构建和验证

在仓库根目录运行。下面的脚本共用 Cargo 目标目录。已设置 `CARGO_TARGET_DIR` 时沿用该目录。

```sh
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${TMPDIR:-/tmp}/faux-target}"
export FAUX_VERIFY_PROFILE=debug
cargo test --locked --offline --manifest-path native/Cargo.toml --features faux-vm/count
cargo build --locked --offline --manifest-path compiler/Cargo.toml --workspace
cargo build --locked --offline --manifest-path pipeline/Cargo.toml --bin faux-pipeline
cargo build --locked --offline --manifest-path native/Cargo.toml --lib --bin program --example reference_time
python3 -B native/program_verify.py --budget 10000000
python3 -B native/demo_verify.py --reference --frames 100 --static
python3 -B native/demo_trace.py --frames 2000
python3 -B native/verify_hybrid.py long
python3 -B native/verify_hybrid.py bench
python3 -B native/verify_hybrid.py report
```

脚本输出到临时目录下的 `faux-native-verify/`，可用 `FAUX_VERIFY_OUT` 覆盖。Linux 需要 clang、nm 和 objdump。macOS 使用 Xcode 工具链。

- `program_verify.py` 选取 conformance 中单版本且通过前端的用例，未纳入的扩展和前端拒绝单列在 `conformance.json`。
- `demo_verify.py` 使用 [流处理负载](../bench/stream/)，可用 `--without-tasks` 单独测去掉挂起任务的版本。两脚本及 `verify_hybrid.py long` 用 `compare-shared` 逐帧比对安全解释器，并检查未修改程序的 `entries.json` 没有解释入口。
- `--reference` 另核对编译器参考会话。`--static` 比较封闭镜像与带替代区域的镜像，检查优化后的 IR 和消除装载地址差异的区域指令。`demo_trace.py` 用这个静态镜像对照参考会话。旧的 `emit-static` 镜像仍可解释任务，这组诊断不能证明原生覆盖。
- iOS 交叉检查生成 arm64 目标文件。在 Apple SDK 与 Rust 目标均可用的机器上可加 `--link-ios`。生成目标文件或链接可执行文件均未验证真机运行。

### 不带文本前端的运行器

在仓库根目录运行以下命令。构建端把依赖和修订体写入变更。接收端省去词法分析器、解析器和内嵌的标准库源码，保留类型、引用、布局和执行计划检查。环境变量只在构建时读取。它与是否允许 JIT 分开选择。

```sh
work=$(mktemp -d)
export CARGO_TARGET_DIR="$work/tools"
cargo build --offline --locked --manifest-path pipeline/Cargo.toml --bin faux-pipeline
cargo build --offline --locked --manifest-path native/Cargo.toml --bin faux-live
FAUX_STRUCTURED_ONLY=1 CARGO_TARGET_DIR="$work/app" cargo build --offline --locked --manifest-path native/Cargo.toml --bin faux-live
python3 -B native/test_structured.py "$work/tools/debug/faux-live" "$work/tools/debug/faux-pipeline" "$work/app/debug/faux-live"
```

上例需要本机支持 JIT。两个策略都检查未改动时的 AOT、拒绝裸文本、应用变更与构建端派生的完整归档一致、运行中自修改、重新发布和再次编辑。第二组由运行中的 Faux 组合结构化模块，再定位新子句中的单次使用。输入 1 得到 2、4、7，单独调用 scale(2) 仍为 4。只撤回被依赖的扩展会返回 Conflict。重开后按来源再改一次子句，得到 12，同时撤回三项扩展后恢复初版身份和结果 2。

最后一组由构建端核对[源码工程](../examples/evolving/project_cli.md)的初版和修订版，再删除原工程、构建缓存、仓库和草稿。接收端从初版接收一次 `"two"` 得到 5。过期的工程修订和原文不符的归档均被拒绝。采用完整修订版后再接收一次得到 12，重新打开导出的应用时从初值调用得到 7。签出的文件保留中文注释和 CRLF。

接收端没有文本前端，无法自行写回工程。外部补丁与程序内的 `revise_definition` 都会报告这一错误。构建端用 `release project export 仓库 输出.json --structured` 显式另存后，两种修改分别在独立实例中生效，各得到 9。

静态受限宿主可运行 `sh runtime/host/test-native.sh static`，其中还检查静态库符号并链接独立 C 客户端。

### 交付物逐帧差分

在支持 LLVM JIT 的平台运行完整语料。部分燃料用例会用尽 500 万步，建议用优化构建。

```sh
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${TMPDIR:-/tmp}/faux-target}"
cargo build --release --locked --offline --manifest-path compiler/Cargo.toml --bin fauxc
cargo build --release --locked --offline --manifest-path native/Cargo.toml --bin program --features faux-vm/count
FAUX_VERIFY_PROFILE=release python3 -B native/program_verify.py --delivery --require-counts
```

`--delivery` 逐例用前端检查预期拒绝的文件、行和错误类别。其余用例从磁盘分别装入两种策略，未变更的程序要求全部预编译。带扩展的用例从第一个合法版本追加剩余扩展，另行全量构建同一个修改后版本。如果根模块必须有接口实现才能编译，报告的 `required` 列出初版所需的包。只有实际追加了包的用例计入增量组。

`--require-counts` 要求所有执行对照都开启计数，并输出报告中的 `coverage`。`compared`、`counted`、`prepared` 分别统计成功对照、启用计数、准备了增量入口的用例数。`entered`、`forward`、`reverse`、`either` 只统计有计数的用例，分别表示实际执行增量、由 AOT 调用增量、由增量调用 AOT、至少有一个方向的跨界。一例可能包含两个方向。省略这个选项时，也能用无计数构建比对结果。

每个配置与重新解码后建立的执行形参考会话逐帧对照状态、事件、任务数、对外效果、故障位置和重试。表现域外调和内建操作的交错也在比较范围内。

默认预算下，脚本再用源码解释器运行一次。源码文件顺序和扩展归属取自发布物，包含追加扩展时首次引入的依赖。各配置的最终快照与源码结果逐字段比较，故障按种类、帧、段、语义位点核对，另查语料中指定的行号和字段。自定预算和源码解释器的固定预算不同，`sourceComparison` 为假，此时仍进行同预算的逐帧对照。结果写入验证目录的 `delivery.json`，含执行身份、入口选择、最终快照和跨后端次数。两种预算都直接对照交付结果中的尝试数、提交数、故障和完整快照，只略去两项帧耗时。另核对全量和增量的入口总数、增量集合及策略。只有 `counted` 为真时才采集运行计数。此时还检查解释指令只归入已生成字节码的区域，区域总和与总指令数一致，两个策略实际跨界的次数按方向、语义位置和目标分别一致。普通调用和 next 以检查互斥和计费后的进入阶段为准，内联造成的物理调用者差异单列在展开信息中。没有执行到的新增入口允许计数为零。

`counts.jit_regions` 按当前区域分别记录进入次数 `calls` 和挂起后的恢复次数 `resumes`。它也包含宿主根和 JIT 内部调用。两侧跨界计数只统计普通调用及 next，单独执行新增任务时可以为零。校验器检查实际进入的 JIT 区域都在计划内，并核对两种配置是否都执行了增量。解释器可在同一增量内内联，区域内部的调用次数无需与 JIT 相同。

修改后程序的性能和复现步骤见 [演化成本实验](../bench/evolution/README.md)。

### 生成程序差分

沿用上面的 `CARGO_TARGET_DIR` 和带计数的 `program`，再编译仓库中的[程序生成器](../fuzz/differential/src/main.rs)。

```sh
cargo build --locked --offline --manifest-path fuzz/differential/Cargo.toml
python3 -B native/test_generated.py "$CARGO_TARGET_DIR/debug/faux-differential" "$CARGO_TARGET_DIR/release/program"
python3 -B native/test_generated.py "$CARGO_TARGET_DIR/debug/faux-differential" "$CARGO_TARGET_DIR/release/program" --named-next
```

普通组和扩展组默认各取种子 0 至 95。可用 `--start` 和 `--count` 指定其他连续区间。脚本逐个核对生成器的源码、装载管线和 VM 结果，再将相同文件按原顺序交给 `compare-delivery`。每例最多执行三帧，遇故障停在相应帧。两种策略逐帧与执行形参考比较，最终快照再与生成器的源码执行比较。含扩展的用例另有修改后全量原生对照。定点数移位应在前端拒绝，单独统计。

`--named-next` 单独生成一组双向跨界调用。对函数入口和一次已求参的调用分别加上包装，打乱 2 至 7 个具名实参的书写顺序。每个实参都回调原生函数记录一位数字。脚本按书写顺序计算记录值，按参数名计算传给下游的值，两者逐帧分别核对。半数用例在第二帧求某个实参时除零，还要核对已提交状态、故障位置和故障前实际完成或进入的调用次数。
