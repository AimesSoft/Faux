# Faux：位置与编辑、带使用次数的小步机器

在本目录运行 `lake build`，再运行 `lake env lean Audit.lean` 打印逐项公理依赖。固定 Lean 4.36.0；只有工具链的 `Std`。`Faux.lean` 是库入口。下列名字除特别标明外都在 `Faux` 命名空间。

## 分层

- `Faux/Schema.lean`：`Ty`、外延值相等 `SameValue` 和 `HasType`。基本值取自然数，字段和 tag 取字符串，键与下标取自然数。
- `Faux/Value.lean`：将有限值树编码成相对路径和单元的表；`view` 读子树，`graft` 改子树。`compileEdit` 决定替换区域、新子树和区域内的延续法则；区域外自动延续。整体赋值穿过字段及仍存在的同名 tag，但绝不穿过键或下标。覆盖已有成员是**在成员处赋值**，不是重建该成员。
- `Faux/History.lean`：规范状态是一条有限历史。`birth` 向前一状态追溯当前存在的出生见证；`survive` 根据单步的旧、新成员存在性及编辑法则运输；`transport` 沿历史逐步运输。`capture` 检查整条路径，`project` 扩展已有有效位置。`resolve` 对每个前缀核验见证。
- `Faux/Clock.lean`、`Faux/Exec.lean`：机器只存当前值、当前槽位的令牌、各编辑区域的局部计数。编辑区域的下一个代数大于所有与它有前缀关系的已存代数，随后合并并删除该区域内的旧计数记录。兄弟区域各自可从 1 开始；身份是根内的 **(路径, 代数)**，不是裸整数。`level_outside` 证明区域外路径的有效计数不变。删键在容器处合并，不为已删的每个键永久留墓碑。`Exec.resolve` 只查当前表，不重放历史；裸转发只是传 `Loc`。
- `Faux/Frame.lean`、`Faux/World.lean`：比较根、路径前缀及共有前缀的见证，不解引用。`write_frame` 证明写后另一位置仍成功且值不变；`world_frame` 也涵盖不同根。
- `Faux/Examples.lean`：五个要求的实例以及跨回滚分支的反例。`Audit.lean`：公理审计入口。

## 定理索引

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

五例依次为 `Examples.equalArray`、`Examples.tagCycle`、`Examples.recordAssign`、`Examples.appendInsert`、`Examples.reinsertKey`。都经执行层形成位置并求值，其中失效例也核验失效前可读，避免以形成失败充当失效。

## 边界与缺口

- `Faux/WeaveSugar.lean` 是纯求值核：输入为已求值整数常量及已求值的匹配对象；尚未把常量折叠、模式编译、覆盖诊断和类型织入接到机器。匹配只重试一次，不把回退值写回原对象。
- `Faux/Stage.lean` 是一个命名数据阶段。冻结输入可由纯生成器闭包捕获；阶段内可见贡献表按生成器身份索引，祖先列表是给定的因果闭包，不是玩家顺序。发布要求每个生成器完成、注册键唯一，按键排序（列表位置即规范编号）。未算 DAG／闭包、未验证加载预算、织入生成器、代码身份或多阶段发布；未覆盖允许同键贡献的其他归并规则，亦不区分失败诊断。

- T1–T5 讨论同一个根的一条历史。`Examples.escapedBranch` 仍能在 Lean 中手动注入兄弟分支的位置；这不是从干净初态出发的一步机器行为。D5 区分这两个陈述。
- `Val` 是底层编码；`HasType` 描述良构输入，不是完整前端。`transition_typed` 覆盖全部合法编辑。`compileEdit` 对越界、错容器、插入已有键等返回 `none`；`transition` 把被拒请求作为空步。需要检查实际成功时用 `Exec.checkedApply`。
- 此实现用列表查找并重制当前槽位表；证明的是语义与无历史实现，不是 O(1) 查找、固定字长计数或真实内存分配。序列追加在重建表示后前缀位置仍有效；没有模拟物理容量和分配器。没有别名容器、跨容器转移、存档遍历序或根销毁再分配。

## 核心 B：如何运行与读证明

`Faux/Machine.lean` 中的 `Faux.B.step` 是唯一执行入口。`Term` 使用 de Bruijn 槽和静态函数编号，没有捕获环境的函数值。`K.callee` 先求目标，`K.arg` 逐个求实参并在该处快照、转移或转发，`Control.invoke` 才检查重叠。`projectAt` 同时供历史模型和机器使用。机器目前是单根、自然数算术；结构编辑通过 `Prim.edit` 携带已经求值的 `Action`。没有源码位置常量，也不能将 `Arg.loc` 写进 `Val`。`handle` 是返回一次操作结果的深处理器子集：处理子句的结果自动交回分隔内的后续计算；没有用户可复制的续体，运行时也没有 `next` 指令；静态词法 `next` 在织入时消去。

`Task` 只含程序点、已求操作数所在的栈和所有权；词法处理器可以随任务保存。标准段出箱在 `Segment`，事务在 `Tx`，两者都不是保存栈帧。段出口只有继续、完成、挂起、故障四种；`finish` 解释出口，帧边界才推进输入。`Config.inputs` 固定各帧的有序根，先入队上一帧挂起者；本核不计算阶段偏序。`Exit`、调用签名及边界指令是扩充接口。`inspectRun` 的步数是测试观察窗口，非语言燃料。

| 请求 | 机械化结果 |
|---|---|
| 缺口 (i) 已证 | `Faux/Subtree.lean` 的 `path_rebuild` 对任意实际存在的良型路径同时证明子树有型、合法替换保型。`transition_typed` 仅假设旧值有型与 `LegalEdit`，无需假设编译成功。`Faux/SequenceEdit.lean` 的 `resize_insert_list`、`resize_erase_list`、`resize_append_list` 对所有地址比较实际 `resize` 产物与 `List.insertIdx`、`eraseIdx`、尾部追加，包括非规范排列的旧值。 |
| 编辑隔离 | `Faux/EditFrame.lean` 的 `edit_frame`、`world_edit_frame` 覆盖所有动作；`edit_survival` 是充要条件：旧有效位置的**每一个前缀见证**都被 keeps 保留且新路径存在，不要求旧值不变。 |
| D1 | `trace_unique` 给出同长度同终态同轨迹；`observable_prefix` 比较不同长度并隐藏静默步。 |
| D2 已证（带 `Inv`） | `config_preservation` 保持 `ConfigWT`，`inv_step` 保持 `Inv`。`trace_sound` 对任意有限 `Trace` 同时给出终点的两项性质，并对事件列表中每个故障给出 `SpecFault`。任意前缀也是此定理的实例。`progress` 不要求程序终止；最小效果行仍是逻辑判断，未提供推导算法。 |
| D3 部分已证 | `inv_step`、`inv_trace` 对任意程序（甚至未类型检查的）保持每个可执行所有权名的总数至多一。含 `.arg` / `.invoke` 在途资源、`.leave` 和嵌套 `.continueWith`。分别检查不可执行备份。`queue_step`、`distinct_resume_ordinals` 和 D4 按挂起发生次数而非任务数据判定至多恢复一次。不强求最终恢复。静态通知核的 `next_twice_rejected` 见后文；一般改传与中止策略未证。 |
| D4 已证（本核调度） | `yield_to_resume` 从实际 `yield` 步，经任意帧内后缀、提交、新帧开始及任意帧内前缀，到达该睡眠槽的恢复序号时，直接推出下一步、相同栈及 owned、挂起后程序点、当前事务、刚提交的检查点及空箱；不假设队首任务等于被保存者。 |
| D5 已证（本核 `step`） | `Provenance.lean` 的 `from_initial` 从空任务队列、`Exec.init` 的任意实际轨迹构造 `RetainedTrace`。日志只在形成根／投影或编辑时扩展，`Follows` 对提交选择活跃日志，对故障选择备份日志。`AtLogs` 在两份历史上分别约束所有活位置。来源不要求当前仍可解析。任意外部存档不能不经验证就作初态。 |
| D6 已证 | `machine_read_safety` / `machine_edit_safety` 只要 `Inv`、实际操作位点及成功结果，就推出形成、当前模型及每个前缀的运输性质；前两者不再是独立前提。覆盖显式读、可失败读的成功分支、投影父路径检查、实参快照和两种写。 |

### 故障边界与剩余证明

| 机器码 | 规范判断 | 已知边界 |
|---|---|---|
| `invalidLocation` | 强制访问断路是 A-3 故障，可失败读取则返回缺失 | 机器还将所有 `compileEdit = none` 都折叠为这个码。规范未把每种非法容器操作（如插入已有键）都指定为断路。类型保持不等于精确的故障码精化。 |
| `overlappingInout` | A-4 的动态显式独占冲突 | `ChecksArgs.cons` 排除 `headClash`；见下文，不能因此删去动态检查。 |
| `zeroDivisor` | R-8 整数除零 trap | 当前算术是自然数子集。 |
| `spent` | B-3 资源静态使用错误，不是合法程序的 trap | `typed_consume_available` 和 `no_spent_or_unhandled` 已证。 |
| `unhandled` | 对闭合且已安装处理器的程序应排除 | 单有开放效果行或声明操作不够。`typed_op_has_handler` 从类型栈和闭合根行推出实际栈有匹配，`handler_search` 对应机器搜索。 |
| `badCall` | 变量越界、非函数调用、模式／参数个数／返回类型错误等应排除 | `no_bad_call` 从 `ProgramWT` 和当步 `TaskWT` 排除全部分支；不依赖位置当前有效。 |

`Arg.loc` 可以临时位于 `Control.ret`，也可位于 `.invoke` 的实参；只检查词法环境会漏掉两者。`Val` 的单元、数值事件以及源项的构造器不能嵌入 `Loc` 或 `K`。睡眠队列属于调度器保存的执行状态，不是用户值。两个相同的 `Task` 可来自两次合法的 `yield`；队列唯一性针对提交帧内的**槽序号**，不是 `Task` 值的 `Nodup`。

没有改变 `step`、时钟、重试或出箱行为。`RootWT` 的 `LeastRow` 仅是针对给定输入输出类型和 Δ 的最小性判断，不是存在性或可计算推导定理。下面记录对 D2、D3 的更新。

## 静态变换 A：实现范围与审计

入口 `Faux.B.W.weave`；需要额外挂起闭合时用 `weaveChecked`。`Weave.lean` 负责绑定与展开，`WeaveTyping.lean` 负责组合保型，`AdviceFlow.lean` 负责资源与行为判断，`WeaveExamples.lean` 计算实际机器轨迹。`Preservation.lean` 衔接 `MachineBoundary.lean` 的局部引理与整机；`YieldClosure.lean` 给出织入后挂起分析。核验：64 个 build jobs，189 条 `#print axioms`；原 178 条输出不变，新增条目未引入其他公理。

### D2：原陈述不成立

`Phantom.counterexample` 仍反驳不带 `Inv` 的原陈述：空的 `sequence basic` 有型，伪槽表在 `[idx 0]` 给出时间戳。第一步读出空编码，第二步分支报 `badCall`。它不满足修正版前提，也不从干净初态可达。

采用的修正只改变定理前提，不改变机器或 `StoreWT`：`segment_exit` 从 `Tracked` 得到当前工作堆的 `SlotsSound`。`ret_exit` 对快照使用 `resolve_typed`、对移动使用 `transfer_sound`，再把 `prepared_snoc` 与下一实参或实际 `invoke` 相接。`invoke_exit` 在最近处理器处拆栈，用同一操作签名对齐子句输入输出；`ret_exit` 在 `continueWith` 处重接。`config_preservation` 分别重建挂起任务、唤醒与启动的队项、提交后的工作堆及故障恢复的检查点。

**编辑失败。** `diagnoseEdit` 先解析路径，再检验编辑前提。`precondition_iff` 与 `diagnose_erases` 分别证明分型及向旧 `checkedApply` 的精确擦除。`editDetail` 可在实际编辑指令处查询细因；`live_edit_failure` 证明插入已有键时位置有效、`LegalAction` 成立、细因是前提失败，但旧观察仍报 `invalidLocation`。A-2/A-3 未给这个状态依赖的失败定名，普通容器类型不能排除它。建议规范增加“路径成功后检查编辑域”，并为域外情况规定返回值或独立 trap；若要求静态排除，须附当步仍有效的存在性/范围证据。不提前增加规范故障。`SpecFault` 仍是**旧码**分类。

**静态重叠。** `checked_no_static_clash` 证明所有参数对通过本分析；裸根/同槽和从它投影的路径可跨参数比较，相邻纯投影可比较路径前缀。跨任意副作用，仅凭两段投影路径同形不能断言出生见证相同。`hidden_alias` 给出通过类型检查的两个不同形参，若环境传入同一个 `Loc` 必冲突；`residual_conflict` 分别给出静态通过与动态列表内的真实重叠对。尚无全程序别名完备性，也未证明求值前后两个列表的逐项对应。

| 乙 | 已证范围 / 未证边界 |
|---|---|
| 1 节点与接口 | `LocalData`、`DataChain`、`HostWT.dataNode` 支持任意 `Ty` 数据结果，保留原 `Local` 接口。`after_data` 证明任意数据结果可跨 `after` 返回，`sequence_after` 验证序列值实际写回且事件恰发一次。`indirectCallSites` 保留原来的单位置动态目标接口；静态目标见 `callSites`。不支持非局部出口。 |
| 2 around | `Body.next` 只在通知语法出现。四个通用糖接受无 `next` 的体；`sugar_calls`、`after_is_return_frame`、`after_exits` 区分返回、故障、挂起后恢复。不是续体调用。 |
| 3 绑定 | 所有选择器只读同一 `Source`，缺失/多处均带目标 ID 报错。`bind_independent` 给出分组独立性。支持按宿主节点名；未支持以补丁体自身为目标。 |
| 4 组合 | `chain` 是词法右嵌套，不追踪运行时调用；`checks_rename`/`args_rename` 对含 `handle` 的原语言及静态别名检查成立。捕获槽与局部变量分开，进入 binder 时下游移位。`weave_perm` 对同一全序的两次成功织入证明**打乱输入也不变**；rank 重复诊断。 |
| 5 擦除 | `successful_splice` 和产物类型 `Except Diag B.Program`：输出只含原 `Term`，没有锚点、补丁、`next` 或补丁解释器。 |
| 6 保型 | `weave_preserves` 从新接口下的有限声明列表证书 `ClosedDecl` 和绑定成功得到原 `ProgramWT`。原节点/叶、通知与相邻链分别检查，**不以产物已良型为前提**。原始叶在新签名下用 `Checks` 复核。`open_effects` 同时证明原判定纯、计数补丁版在新读写行下良型。`weave` 可执行地查作用域、自身效果上界、封闭效果与选定的 `linear`；`ClosedDecl` 是额外的证明判断，不是其可执行返回值。`weaveChecked` 另算挂起闭合；不推导其他效果或能力协议，不支持取位置/消耗捕获及非局部出口。 |
| 7 next / linear | `zero_one_many`、`next_twice_rejected` 直接对通知语法及同一不可复制名的下游 Δ 转移陈述。`linear_sound` 对有限通知控制流的全部分支、停止前缀和正常完成给出次数界；未证这套入口标记轨迹与任意 CEK 轨迹的模拟，也没有改传新资源实参语法。 |
| 8 机器衔接 | `woven_sound` 用 `woven_initial` 建立良型初态，再应用 `trace_sound`。假设是织入成功、`ClosedDecl` 证书、初值有型且输入根满足 `RootWT`；不假设任何中间配置良型。 |
| 9 实例 | `layer_runs`、`ordering`、`reentry`、`captured`、`eliminated_loop` 均从 `weave` 到原 `step`。显式展开四个成员，检查旧版无命中、计数补丁版最终值 4 且事件按序为 `[1,2,3,4]`。捕获的是局部环境中持有的 `place`，不是可重绑定的普通 `let`。 |
| 10 W-1 | `Sugar.selectBranch` 已覆盖分支选择，但 `Interface` 仍是已闭合输入。尚需合并字段/变体、补构造和默认值、检查匹配覆盖与回退负载类型；随后用新 Σ 重算路径类型、槽权限和调用签名。 |

**对表层的约束。** 节点授权可捕获的槽，通知逐槽声明权限；只声明“能写世界”并不授权写某个局部。值快照、位置转发、消耗必须分写，尤其不要把内层 `next` 宏展开成重求实参的调用。多 `inout` 还需在进入内层通知前执行一次重叠检查，否则 `replace` 可能遮掉应报告的故障。`self` 只计自身操作，`next` 的效果来自下游，不能以原声明行作为组合上限。`linear` 检验的是进入次数，不是返回次数；本核闭合的通知语法没有循环、把 `next` 存为值或在任意回调中调用它的入口。若增加这些构造，需要次数摘要或拒绝无摘要的逃逸。挂起时未完成，恢复后才能执行 `after`。

### 可计算例子

**W-5 静态已证，动态边界未证。** `weaveChecked source patches roots sync` 在原 `weave` 后运行检查。节点编号先是产物函数，再是调用方提供的任务根；同步入口由编号指定，越界报错。`marking_exact` 证明有限工作表标记的节点恰为图上可达某个 `yield` 的节点（包括递归图）；`caller_marked` 将标记传至任意多层调用者。`sync_diagnostic` 给出第一个冲突同步入口的完整反向路线和织入后 `yield` 的项内地址。`injected_path` 经真实织入，报告注入点所在函数 1 → 函数 0 → 根 2，项内地址 `[0]`。

该图是过近似，不是动态调用链或精确目标推导：直接用户调用取指定目标；间接调用或动态操作分派保守纳入全部可能宿主（包括根），不剪不可达分支。诊断指向产物位置，尚无源补丁位置映射。`yield_at_task_root` 对正在执行 `yield` 的良型机器配置证明其任务根效果行含 `suspend`。这**不等于**证明执行未穿过同步外部边界：机器的 `leave` 只保存资源，不记录外部入口身份。还需用带入口标记的影子栈关联实际检查过的根、函数调用和处理器捕获/恢复；不能把根效果行充当该动态证据。

**直接调用的层边界。** `callSites` 在调用方给出的基程序末尾追加入口与逐层声明；目标由 `Fin base.length` 固定，层使用目标的传递模式。每层的 `actuals` 在到达下游时才求值；`none` 按声明顺序裸转发。`K.arg` 逐项快照或转移，`invoke` 在运行下一层体之前以本次实参判重。`woven_callSites_sound` 仍要求为生成声明提供 `ClosedDecl`，不是自动推导器。`own_layer_runs` 从已有资源的挂起任务出发，重复消耗例是未通过静态认证的负例，不是良型程序可报 `spent`。

此构造只表示**已分层、静态目标、层内只捕获形参**的调用；每个可改传的通知须有独立层，同层所有 `next` 共用一组表达式。尚未从同一源位点的通知自动拆层，也未支持不同 `next` 出现处各自改传、从通知局部取得新资源再次 `next`，或证明层帧与任意宿主槽内联等价。原动态目标接口 `indirectCallSites` 仍限制至多一个位置，不能接管 `own`。

`Faux/MachineExamples.lean` 的 `compound12`、`bare_and_dead`、`argumentFaults`、`suspendConsumeRollback` / `exactRollback`、`publishRollback` 依次对应 (a)–(e)。其中 (d) 从有一个资源持有任务的提交点出发；第一次唤醒是启动该任务，第二次才是唤醒它在程序内新产生的挂起。检查每步可执行资源（不把不可执行的事务备份再算一次）无重复，最终是**整个**预期检查点。额外的 `nearestHandler` 区分最近匹配、不匹配及外层同名处理器。全库实例由内核计算或定义等式检查。

### 设计回馈

推荐局部时钟**随检查点回滚**。这样原样重放可得到相同的私有见证，不需另证名字重命名。单调不回退的高水位只能避免部分新生令牌碰撞，不能阻止带出一个指向未重建根的旧位置；它还使精确状态重放依赖被放弃的尝试。若必须使用单调宿主句柄，应把供应器放在语义外并证明对逻辑名的重命名精化。

D5 约束**形成和流动的来源**，而非禁止相等的 `Loc` 数据：`sameRootDifferentFormation` 给出两次形成具有相同见证的例子。回滚后不会从废弃工作副本挑选环境或续体；未来输入只有源项，不携带位置或任务。若恢复后整帧失败，原存档仍可在外壳显式重试中恢复，跨废弃尝试的物理“总共一次”不符合 R-5。本核的 `Faulted` 没有重试步，未建模外壳改写存档或迁移。
