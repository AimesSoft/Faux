# Faux 形式化证明与核心形参考实现（`formal/`）

本目录包含两套基于 Lean 4 的内容：

1. **核心语义的机器检查证明**（`Faux/*.lean`）：涵盖位置与编辑、带使用次数的小步求值机器、静态织入、挂起闭合与阶段交换，已有审计见 `Audit.lean`。
2. **可执行的核心形参考实现**（`Faux/Core/*.lean`，可执行目标 `fauxcore`）：读入 `fauxc emit` 产出的核心形 JSON 制品，执行链接、织入、验证与逐帧运行，与 Rust 参考解释器逐帧对照（归因于 Rust 的差异为 0）。目前正在证明“织入不破坏类型检查”（`Faux/Core/WeaveCheck.lean`），已证一部分。

区域版本代价模型的 Lean 证明在 `formal-cost/`，对照前端在 `formal-front/`。

## 构建与检查

固定使用 `lean-toolchain` 指定的 Lean 4.36.0，只依赖工具链自带的 `Std`。在本目录运行：

```sh
lake build
lake env lean Audit.lean
```

`lake build` 同时构建库 `Faux` 与可执行文件 `fauxcore`；`Audit.lean` 打印各已审计定理的公理依赖。

运行核心形参考实现的样例、反例及与 Rust 的逐帧对照：

```sh
python3 samples/check.py
python3 samples/emit_compare.py ../compiler/target/release/fauxc
```

用 `python3 samples/test_emit_compare.py` 单独检查比较器的拒绝判定，不需要 Lean。逐帧对照会分开统计发射前的装载检查和发射后由两个装载器报告的拒绝。前者没有执行 Lean。后者要核对 Rust 的文件、行和规则以及 Lean 的规则。对于控制脚本中的 `bad-load`，还核对 Lean 报告的加载失败次数。

## 持续演化子集

`Faux/Evolution.lean` 对应 03 第四节中的零参计数器，单独使用 `Faux.Evolution` 命名空间。此次离线环境未提供 Lean 4.36.0，**新增模型、证明脚本和示例未经 Lean 编译及内核检查**。上面的构建和审计命令用于复核。

- 图中的身份为模块与声明编号，版本相等还要求来源和正文一致。检查追加后的所有声明、替换子句身份唯一，替换目标是已定义的普通函数，一个目标至多一个替换。正文仅允许 i32 常量和同模块的零参调用。作用域已经过解析，无局部捕获。缺失目标和越界字面量拒绝，调用循环由深度界转成故障。
- 工作进入时固定程序和代次，提交时从当前计数读入。一个已登记的工作可以阻塞采用。故障放弃写入并结束工作。采用依次检查实例、代次、活动工作和迁移结果。这里只模拟迁移失败或保留计数，不展开迁移算法。代次使用无界自然数，模型不模拟代次耗尽。
- 模型没有覆盖参数和所有权、子句内的再次编程、排序、并发调度、外部操作、装载器或机器码。它与现有小步机器的对应关系尚未证明。

对应 Rust 检查为 `cargo test --locked --offline --manifest-path ../pipeline/Cargo.toml --test evolution_bounded --test evolution`。前者编译两种 A 和两种 B，分别从初版和 A 开始，穷举异实例、采用后撤销、活动工作、迁移故障、0 到 2 次普通提交和工作写后故障的 768 个短交错。逐项核对当前程序、代次、值、工作版本和采用结果。作用域、来源与类型另有正反例。这些测试直接运行 Rust 参考实例，没有调用 Lean，也没有证明两者等价。

## 目录分层

以下名字除特别标明外均位于 `Faux` 命名空间，`Faux.lean` 是库入口。

- **运行核心 A（位置与编辑）**
  - `Faux/Schema.lean`：`Ty`、外延值相等 `SameValue` 与 `HasType`。基本值取自然数，字段和 tag 取字符串，键与下标取自然数。
  - `Faux/Value.lean`、`Faux/Subtree.lean`、`Faux/SequenceEdit.lean`：将有限值树编码成相对路径与单元的表（`view`、`graft`、`compileEdit`），覆盖整体赋值穿越字段/同名 tag（不穿越键或下标）以及序列插删与追加。
  - `Faux/History.lean`、`Faux/Clock.lean`、`Faux/Exec.lean`：对比规范历史模型（`birth`、`survive`、`transport`、`capture`、`project`、`resolve`）与不保留历史的局部令牌执行层（`level_outside` 证明区域外有效计数不变，删键在容器处合并而不永久留墓碑）。
  - `Faux/Frame.lean`、`Faux/World.lean`、`Faux/EditFrame.lean`：比较根、路径前缀与共有前缀见证，证明非重叠位置的读写隔离（`write_frame`、`world_frame`、`edit_frame`、`world_edit_frame`）。
  - `Faux/Examples.lean`：五个关键场景实例（`Examples.equalArray`、`Examples.tagCycle`、`Examples.recordAssign`、`Examples.appendInsert`、`Examples.reinsertKey`）与跨回滚分支反例（`Examples.escapedBranch`）。
- **运行核心 B（小步机器、所有权、任务与事务）**
  - `Faux/Machine.lean`、`Faux/MachineBoundary.lean`、`Faux/Typing.lean`、`Faux/ConfigTyping.lean`、`Faux/FaultTyping.lean`、`Faux/Preservation.lean`：单步入口 `Faux.B.step`、类型保持、进展与故障分类。`Term` 使用 de Bruijn 槽和静态函数编号；`handle` 为返回一次结果的深处理器子集；运行期没有 `next` 指令，静态词法 `next` 在织入时消去。
  - `Faux/Ownership.lean`、`Faux/Provenance.lean`、`Faux/Scheduler.lean`、`Faux/Suspension.lean`、`Faux/MachineExamples.lean`：可执行资源总数至多一、位置来源追踪、任务挂起与至多恢复一次、帧回滚和样例。
- **静态变换（织入、语法糖与阶段构建）**
  - `Faux/Weave.lean`、`Faux/WeaveTyping.lean`、`Faux/AdviceFlow.lean`、`Faux/CallLayers.lean`、`Faux/YieldClosure.lean`、`Faux/WeaveExamples.lean`：绑定与展开（入口 `Faux.B.W.weave`、`weaveChecked`）、组合保型、`linear` 次数界、直接调用层边界与挂起传播分析。
  - `Faux/WeaveSugar.lean`、`Faux/Stage.lean`：可交换数值修改的排列无关性、枚举回退重试，以及命名数据阶段内无因果依赖生成器的交换性。
- **核心形参考实现与验证（`Faux/Core/`）**
  - `Artifact.lean`、`Link.lean`、`Loaded.lean`、`Verify.lean`、`Eval.lean`、`Runner.lean`、`Places.lean`、`Numeric.lean`、`BinaryFloat.lean`、`RuntimeValue.lean`、`Machines.lean`、`Main.lean`：构成可执行核心形解释器 `fauxcore`。
  - `WeaveCheck.lean`：证明核心形链接与织入保持声明与补丁层检查通过（进行中，已证 `wovenLayer_check_same`、`weaveLayers_checked_noParams`、`weaveCode_verify_eq`、`link_verify_eq`、`adjustValue_layers_perm`、`weaveCode_decl_checked`、`checkedWeave_decl_checked` 等部分性质）。

## 定理索引

### 位置、编辑、织入与阶段交换

| 性质 | Lean 名字 | 陈述要点 |
|---|---|---|
| T1 | `survive_injective`、`survive_image`、`fresh_ne_past` | 有像的来源唯一，像确实在新状态存活；任一历史前缀中同址的旧出生见证不同于后来新生见证。异址本就有不同身份。 |
| T2 | `block_single`、`block_compose`、`transport_append` | 按块的起止状态定义的映射在单步等于 `survive`，在连接两块时等于偏函数复合；独立的逐步运输也满足拼接律。 |
| T3 | `no_resurrection` | 形成时任一步见证在某前缀运输为 `none`，则接任何有限后缀都读失败，无需比较前后值。 |
| T4 | `location_safety`、`write_safety` | 读成功当且仅当形成时全部见证逐步延续，且读出的是原路径的当前子树；写成功也恰在连续延续时，且只在该路径执行所给赋值。 |
| T5 | `init_models`、`apply_models`、`resolve_refines` | 从初态或任一相关状态对开始，执行任意有限编辑序列，两种解析对任意位置给出相同的 `Option Val`。 |
| T6 | `overlap_symmetric`、`structural_prefix_overlap`、`world_frame` | 对称；含见证的步骤列表前缀蕴含重叠，即使两者失效；不重叠且原读写均成功，则写后原读仍给相同值。 |
| 直接调用织入 | `B.W.woven_callSites_sound`、`B.W.layer_entry_step`、`B.W.layer_move_step` | 每层是原机器的调用；有 `ClosedDecl` 的产物对任意 `step` 轨迹保型。进入层体前检查本次实参，最后一个消耗实参的转移在进入前已完成。 |
| 调用见证 | `B.W.Examples.mixed_closed`、`original_and_next_checks`、`own_layer_runs`（后二者同命名空间） | 两位置交换并转移一个资源的闭合证书；原位／改传重叠不能被 `replace` 吞掉；同一资源再次转发报 `spent`。 |
| 修改／匹配 | `Sugar.modify_perm`；`Sugar.original_wins`、`Sugar.subject_preserved`、`Sugar.fallback_retry` | 整数精确加、乘、夹后只验一次范围，任意排列给相同成功值或失败。旧分支命中时保持其结果；全部未命中才用回退值重比，原值保留。 |
| 同阶段交换 | `Stage.frozen_swap` | 不同身份、互不在对方因果祖先中的两个相邻生成器可交换；对任意前后缀，冻结结果（含失败）相等。 |

### 小步机器与运行时性质（D1–D6）

| 项目 | 机械化结果与 Lean 名字 |
|---|---|
| 子树与序列编辑 | `Faux/Subtree.lean` 的 `path_rebuild` 与 `transition_typed` 覆盖良型路径与全部合法编辑；`Faux/SequenceEdit.lean` 的 `resize_insert_list`、`resize_erase_list`、`resize_append_list` 将实际 `resize` 产物与 `List.insertIdx`、`eraseIdx`、尾部追加对齐。 |
| 编辑隔离 | `Faux/EditFrame.lean` 的 `edit_frame`、`world_edit_frame` 覆盖所有动作；`edit_survival` 给出旧有效位置延续的充要条件。 |
| D1（确定性） | `trace_unique` 给出同长度同终态同轨迹；`observable_prefix` 比较不同长度并隐藏静默步。 |
| D2（带 `Inv` 的保型与进展） | `config_preservation` 保持 `ConfigWT`，`inv_step` 保持 `Inv`；`trace_sound` 对任意有限轨迹同时给出终点性质与每个故障的 `SpecFault`；`progress` 不要求程序终止。不带 `Inv` 的原陈述由 `Phantom.counterexample` 反驳。 |
| D3（所有权与至多恢复一次） | `inv_step`、`inv_trace` 对任意程序保持每个可执行所有权名总数至多一；`queue_step`、`distinct_resume_ordinals` 按挂起序号判定至多恢复一次；静态通知核有 `next_twice_rejected`。一般改传与中止策略未证。 |
| D4（挂起与跨帧恢复） | `yield_to_resume` 从实际 `yield` 步经提交、新帧开始到达该睡眠槽恢复序号时，推出下一步及原栈、所有权、程序点、检查点与空出箱。 |
| D5（来源追踪） | `Provenance.lean` 的 `from_initial` 从干净初态构造 `RetainedTrace`，提交选活跃日志，故障选备份日志；`sameRootDifferentFormation` 说明约束的是形成和流动来源而非值唯一。 |
| D6（机器读写安全） | `machine_read_safety`、`machine_edit_safety` 仅需 `Inv`、操作位点与成功结果即推出形成、模型与每步运输性质。 |

核心机器的故障边界与排除证明：

| 机器故障码 | 规范对应 | 已证性质与边界 |
|---|---|---|
| `invalidLocation` | A-3 断路故障 | 同时折叠了 `compileEdit = none` 的前提失败；细分诊断见 `diagnoseEdit`、`precondition_iff`、`diagnose_erases`、`editDetail`、`live_edit_failure`。 |
| `overlappingInout` | A-4 动态独占冲突 | 静态检查见 `checked_no_static_clash`；`hidden_alias` 与 `residual_conflict` 说明不能据此省去动态重叠检查。 |
| `zeroDivisor` | R-8 整数除零 | 小步机器算术为自然数子集（完整数值语义在 `Faux/Core/Numeric.lean` 与 `BinaryFloat.lean`）。 |
| `spent` | B-3 重复消耗 | `typed_consume_available`、`no_spent_or_unhandled` 排除良型程序触发此码。 |
| `unhandled` | 未处理操作 | `typed_op_has_handler`、`handler_search` 对闭合且已装处理器的程序排除此码。 |
| `badCall` | 非法调用或槽越界 | `no_bad_call` 从 `ProgramWT` 与 `TaskWT` 排除全部分支。 |

机器行为实例位于 `Faux/MachineExamples.lean`：`compound12`、`bare_and_dead`、`argumentFaults`、`suspendConsumeRollback`、`exactRollback`、`publishRollback`、`nearestHandler`。

### 静态织入与挂起传播

| 范围 | Lean 名字与边界 |
|---|---|
| 节点与接口 | `after_data`、`sequence_after` 支持任意 `Ty` 数据结果；不支持非局部出口。 |
| 通知与糖 | `sugar_calls`、`after_is_return_frame`、`after_exits` 区分返回、故障与挂起恢复。 |
| 绑定与组合 | `bind_independent`、`checks_rename`、`args_rename`、`weave_perm` 证明绑定分组独立、含 `handle` 的重命名保型、以及打乱输入列表不改变结果。 |
| 擦除与保型 | `successful_splice`、`weave_preserves`、`open_effects`、`woven_initial`、`woven_sound` 证明织入产物不含补丁构式且保持整机轨迹安全；依赖 `ClosedDecl` 证书。 |
| `next` 与 `linear` | `zero_one_many`、`next_twice_rejected`、`linear_sound` 给出有限通知控制流的次数界；未涵盖带循环或逃逸 `next` 的情况。 |
| 挂起闭合 | `marking_exact`、`caller_marked`、`sync_diagnostic`、`injected_path` 覆盖静态调用图过近似分析与诊断路径；`yield_at_task_root` 仅证明任务根效果行含 `suspend`，动态同步边界影子栈尚未证明。 |
| 织入实例 | `layer_runs`、`ordering`、`reentry`、`captured`、`eliminated_loop` 从 `weave` 贯通到 `step`。 |

## 边界与尚未完成的工作

- `Faux/Core/WeaveCheck.lean` 正在证明核心形“织入不破坏类型检查”，目前覆盖无参层、同参层与声明检查保持等部分情形，尚未覆全所有织入情形。
- `Faux/WeaveSugar.lean` 是纯求值核，尚未把常量折叠、模式编译、覆盖诊断和开放类型织入（W-1）接到小步机器。
- `Faux/Stage.lean` 对单个命名阶段建模，未涵盖 DAG 拓扑计算、多阶段发布与加载预算验证。
- 位置与编辑模型证明的是语义与局部令牌等价，不建模 O(1) 物理数据结构、内存分配或固定字长溢出；外部存档恢复前仍需校验，不能不经验证直接作为初态。
- 直接调用层边界（`CallLayers.lean`）目前针对已分层、静态目标且层内只捕获形参的调用，尚未涵盖自动拆层或同一层内不同 `next` 各自改传资源。
- 局部时钟应随检查点回滚（原样重放可复现相同私有见证），本核 `Faulted` 不包含外壳重试或存档迁移。
