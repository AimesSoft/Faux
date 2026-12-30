# C 宿主与可替换程序

`runtime/include/faux_host.h` 描述 v1 函数表。静态库 `faux-host` 默认带原生装载器。桌面环境默认 AOT 和按需 JIT，静态入口使用 AOT 和解释增量。关闭默认特性可以独立构建参考执行宿主。

在仓库根目录运行以下命令。

```sh
cargo test --locked --offline --manifest-path runtime/host/Cargo.toml
CC=clang sh runtime/host/test-c.sh
CC=clang sh runtime/host/test-native.sh
CC=clang sh runtime/host/test-native.sh static
```

C 测试用 `release pack` 制作发布物，交给 C11 客户端打开。三条 C 测试命令都能在缺少 `std/game.fox` 的源码树中构建发布工具和宿主。常规原生测试还编译静态符号表和可装载的应用目录，在 Linux 上检验静态入口和两种增量配置。Rust 集成测试用临时文件和本机 TCP 环回验证实际 I/O、失败值和完成事件。

## 静态交付

在 iOS 等 Apple 移动目标、已识别的受限主机目标和缺少 Unix 或 Windows 动态加载接口的平台，构建时移除 ORC 和原生动态加载器，禁止在设备上编译或缓存动态库。两个原生入口中只保留 `open_linked`。`open` 仍可显式选择参考执行。开发机上可用 `FAUX_STATIC_RUNTIME=1` 为目标静态库选择相同策略。

下面的命令从完整发布物生成静态目录、LLVM IR、托管区域、符号表和两个 C 头文件。带 `--static-only` 时，生成这些文件无需本机 Clang。编译目标对象时使用目标工具链，链接时还需要目标运行库和 `libfaux_host.a`。把原发布物和 `catalog.json` 一起交给 `open_linked`，符号通过 `symbols.c` 中的 `resolve` 提供。

```sh
cargo run --locked --offline --manifest-path runtime/host/Cargo.toml \
  --example link -- program.json out --static-only
FAUX_CROSS_TARGETS="arm64-apple-ios16.0 arm64-apple-ios16.0-simulator aarch64-none-elf x86_64-pc-windows-msvc" \
  CC=clang sh runtime/host/test-native.sh static
```

`test-native.sh static` 在本机把同一发布物交给普通构建工具和无文本前端的静态工具，逐字节核对输出。再检查静态宿主没有内嵌标准库文本、源码解析器、ORC 装载符号和原生动态库引用，运行 C 客户端的原生入口、增量解释、失败迁移和成功迁移。`FAUX_CROSS_TARGETS` 另用 Clang 内建头文件为每个目标编译三个对象。此项不覆盖交叉链接和真机执行。

新生成的 `symbols.c` 引用 `program.ll` 和 `hosted.c` 中绑定基础发布物与目录的符号。即使入口名相同，只替换另一次构建的其中一个对象也会在链接时失败。首次打开时，`open_linked` 通过 `FAUX_LINKED_IDENTITY` 识别这种表并检查标识。发布物或目录与表不符会得到 `FAUX_UNAVAILABLE`。旧表直接打开原版仍由宿主保证三者一致。符号查询函数遇到未知名称应返回空指针。

静态应用可以独立保存 `"export"` 返回的完整定义。重启时，`open_linked` 的第一个输入可传 `{"base":原始发布物,"current":导出的发布物}`，两项都是 JSON 对象。目录使用原始 `catalog.json` 字节，符号表须包含 `link` 生成的版本与目录标识。先核对基础版本、目录和宿主链接的标识，再检查目标发布物并重建执行计划。仍有效的 AOT 入口继续使用，新实例按目标定义初始化状态。此操作不会恢复旧进程中的任务或资源。单独打开原始发布物仍可用旧符号表。标识只核对来源一致性，宿主负责提供可信的基础构建和地址表。

在原生实例上通过 `call` 发送 `"checkpoint"`，得到 `{"current":"…","state":"…"}`。两个字符串分别编码当前完整发布物和已提交状态。复制或保存整个返回值，再按通常约定释放输出。动态加载的客户端先核对函数表大小及指针，调用 `resume_package(directory, profile, checkpoint, &instance, &out)`。静态客户端将 `{"base":原始发布物,"resume":检查点对象}` 传给 `open_linked`，使用原目录和符号表。两者都只为即将恢复的版本准备增量。

恢复时核对执行身份，允许在 JIT 和解释增量之间切换。发布代次、根值、实体、已完成的程序申请结果随检查点保留。挂起工作、回调、活动借用、未领取的请求和输出等会阻止保存。恢复生成独立实例，旧宿主的句柄、注册、试验和采用计划不能沿用。检查点不保存机器码或任务栈。参考执行器返回 `FAUX_UNAVAILABLE`。

静态测试还会链接[自修改程序](../../examples/evolving/self_edit.fox)。[独立 C 客户端](tests/self_reopen.c)在找不到外部工具的环境下让 Faux 提交结构化模块，按查询到的调用位置修改其中一处使用，导出并重开，再改新增的子句并一起撤回。各次结果为 2、4、7、12、2，撤回后归档与原始导出逐字节相同。Faux 还会改写已有函数体中的文本常量。导出、关闭和重开后读到 `new "label"`，再次提交旧版本的编辑得到 `Stale`。

## 调用

`faux_host_api(1)` 返回进程内有效的函数表。先核对版本和大小。`open_package` 接收可信原生应用目录的 UTF-8 路径和执行配置，`open_linked` 接收同一可信构建的发布物、静态目录与符号查询函数。地址在进程内保持有效。两者在关闭默认特性时为空。单独使用 `open` 会显式选择参考执行器，只需传入发布物 JSON。输入均为显式长度的 UTF-8 JSON。输出由库分配，调用方对每个输出调用一次 `release`，出错时也一样。所有调用结束后调用一次 `close`。不导出托管对象的内部地址。

失败时仍按 `FauxStatus` 返回错误码。输出对象含 `status` 和 `error`，分别为类别和说明。无效的 C 接口参数另列 `input`，指明 `command`、`profile`、`checkpoint` 等输入。跨实例传递活计划号仍单独报告所属实例不符。`Blocked` 的 `blockers` 数组逐条列出原因。输出缓冲区带长度，不保证以 NUL 结尾。

`Fault` 响应给出发生故障时的 `version` 和 `generation`。附带工程时还给出 `projectRevision`。`trial_work` 和 `trial_drain` 使用试验分支当时的版本和代次。`fault` 内含相同的版本和工程修订，以及故障类别 `kind`、节点 `site.node`、节点内序号 `site.ordinal`、段 `segment` 和帧 `frame`。能定位到工程原文时，`fault.projectSource` 给出相对路径 `path` 和从零计数的半开字节范围 `range`，`fault.line` 和 `fault.column` 从一计数。

`call` 的命令与返回值如下。名称为完整限定名，实参和结果采用执行布局。

| 请求 | 含义 |
| --- | --- |
| `"report"` | 查看当前程序版本、执行身份和配置。原生宿主另列基础入口和实际编译的增量 |
| `"requests"` | 取走未注册同步处理器的已提交外调请求，返回 `call` 和 `args` |
| `"typed_requests"` | 取走同一个队列中的请求，每项另有发出时的 `version`、`generation` 和调用点的 `layout` |
| `"saves"` | 按提交顺序取走存档请求及拒绝原因，第二次领取返回空数组 |
| `"output"` | 按提交顺序取走线上 `print` 文本数组，再次领取返回空数组 |
| `"status"` | 取版本、代次、阻塞者、待处理的操作、尚未释放的分支、调试引用、注册、闭包、句柄和借用 |
| `"roots"` | 按版本和代次枚举持久根、实体出生号和实际安装的组件，返回布局名 |
| `"snapshot"` | 复制当前根值和组件值，闭包以宿主引用号交付 |
| `{"track":{"name":"service::total"}}` | 跟踪根的位置，返回句柄号 |
| `{"track":{"entity":2,"name":"sensor::Reading","path":[{"Field":"value"}]}}` | 跟踪出生号为 2 的对象上的组件字段 |
| `{"read":{"id":1}}` | 复核位置见证并复制当前值 |
| `{"hold_resource":{"generation":0,"origin":"archive writer"}}` | 绑定外部资源到当前代次，返回独立的资源号 |
| `{"borrow":{"id":1,"origin":"serializer"}}` | 从有效句柄登记借用，返回单独的借用号 |
| `{"release":{"id":2}}` | 释放一份调试引用、注册、闭包、外部资源、借用或句柄，返回 `null` |
| `{"invoke":{"entry":"service::step","args":[2]}}` | 接纳同步工作，按当前版本调用，返回值 |
| `{"work":{"entry":"service::delayed","args":[3]}}` | 接纳按值传参的函数或任务，首次挂起返回 `{"status":"Suspended"}`，直接完成返回 `{"status":"Completed","value":结果}` |
| `{"register":{"entry":"service::step","params":["i32"],"result":"i32"}}` | 校验参数及结果布局，注册逻辑入口，返回注册号 |
| `{"deliver":{"id":3,"args":[2]}}` | 以注册号投递新消息，按接纳时的版本执行 |
| `{"begin":{"entry":"service::step"}}` | 绑定当前版本的回调，返回操作号 |
| `{"complete":{"id":1,"args":[4]}}` | 以原工作续体重入，返回回调的结果 |
| `{"cancel":{"id":1}}` | 竞争取消，成功时外部效果仍需按操作号对账 |
| `{"submit":{"entry":"service::delivered","request":{"read":{"path":"data.bin"}}}}` | 提交异步请求，返回操作号 |
| `{"poll":{"id":2}}` | 未到达时返回 `{"ready":false}`，到达时投递一次并返回 `ready` 和 `result` |
| `"drain"` | 推进当前版本的挂起工作和延迟队列一次，返回当前状态 |
| `{"inspect":{"name":"service::step"}}` | 查询定义、来源与使用位置。省略 `name` 时查看程序目录 |
| `{"frames":{"region":"service::step"}}` | 查询当前执行计划中这个区域的展开帧、来源与实际实现 |
| `{"pin":{"generation":1,"origin":"billing breakpoint"}}` | 保留当前代次的程序及执行计划，返回调试引用号。代次不符返回 `Stale` |
| `{"pin_report":{"id":5}}` | 查询该引用保存的选版报告 |
| `{"pin_inspect":{"id":5,"name":"service::step"}}` | 查保存的定义与来源。省略名称查程序目录 |
| `{"pin_frames":{"id":5,"region":"service::step"}}` | 按保存的执行计划解析展开帧 |
| `"project"` | 查询正在执行的源码工程、文件顺序、来源和字节范围。无工程时返回 `FAUX_UNAVAILABLE` |
| `{"prepare_project":{"generation":0,"version":"…","projectRevision":"…","current":"…"}}` | 提交工具端核对的完整工程候选，返回采用计划号。可选 `migration` 与 `prepare` 相同 |
| `{"prepare_release":{"generation":0,"version":"…","projectRevision":"…","targetVersion":"…","targetProjectRevision":"…","current":"…"}}` | 显式选择已发布的完整归档，返回采用计划号。允许跳版、回退，支持可选的 `migration` |
| `{"check_edits":{"version":"…","edits":[…],"name":"adjust::scale"}}` | 按指定版本检查编辑并查询候选。省略 `name` 查候选目录 |
| `{"adopt":{"base":"…","edits":[…]}}` | 提交绑定当前版本的变更，阻塞时不自动重试 |
| `{"prepare":{"generation":0,"change":{"base":"…","edits":[…]}}}` | 返回[采用计划](#保留计划等旧工作完成)的编号，可检查、预演、采用或排空 |
| `{"migrate":{"generation":0,"change":{"base":"…","edits":[…]},"migration":[{"convert":["service::total","service::total","adjust::scale"]}]}}` | 同时提交变更和显式状态迁移，核对预期发布代次与基础版本 |
| `"export"` | 排空后导出可编辑定义，不导出内存或栈 |
| `"checkpoint"` | 原生实例排空并交付输出和请求后，保存完整定义和可恢复的状态 |

`status.pins` 按引用号列出 `origin`、版本和代次。调试器可在采样时保留引用，在线上撤回相应定义后再解析旧帧。调试引用只延长定义和实现的寿命，不保存业务状态和现场采样，也不阻止换版。用 `{"release":{"id":5}}` 释放引用。释放后或从其他实例查询返回 `Stale`。

附带[源码工程](../../spec/proposals/evolution/06-随应用分发源码工程.md)时，`status`、调试引用和 `typed_requests` 还标出各自的 `projectRevision`。只有注释发生变化时，`version` 可以相同。此时仍须核对工程修订，`open_linked` 会保留 `current` 所带的确切工程。检查点的工程修订也必须与恢复的定义一致。

对这样的版本调用 `check_edits` 时须同时给出 `version` 和 `projectRevision`，再将报告中的整个 `change` 传给 `prepare` 或 `trial`。无文本前端的接收端可用 `prepare_project` 接收由工具端生成的候选。`generation`、`version` 和 `projectRevision` 填实例当前状态的三个值，`current` 填候选的完整发布物 JSON 字符串。基础已变时返回 `FAUX_STALE`。计划可照常预演、排空和采用，采用前 `project` 仍返回旧工程。见 [C11 用例](tests/project.c)。

只有结构化定义的实例可在首次 `prepare_project` 时省略 `projectRevision`，显式附加一份完整工程。已有工程后必须给出当前修订，候选须为该工程的直接后继或原版本。

实例错过中间版本或需要回退时，宿主可以用 `prepare_release` 选择目标归档。`generation`、`version` 和 `projectRevision` 仍对应当前实例，`targetVersion` 和 `targetProjectRevision` 对应宿主选定的发布记录，`current` 填该记录的完整发布物 JSON 字符串。哪一端只有结构化定义，就省略该端的工程修订。任一身份不符返回 `FAUX_STALE`，归档核验失败返回 `FAUX_CONFLICT`。采用时按线上当前数据迁移，成功后代次递增，失败时旧版本和数据保持不变。

`check_edits` 只读，版本不符返回 `FAUX_STALE`。返回 `FAUX_OK` 时仍要检查报告。只有 `change` 存在时才可把它交给 `prepare`，报告还包含影响 `impact` 和候选查询 `candidate`。有冲突时返回 `error`，需要重绑的选择器和各候选的差异列在 `selectors`。查询不分配计划号，不影响已有计划。普通 `preview` 则会试算指定计划的数据迁移。

`work` 在挂起时提交本段写入。恢复时仍运行原来版本，排空前阻止采用和导出。恢复失败会丢弃本次推进的写入，修正条件后可再次 `drain`。宿主通过 `output` 主动领取已提交各段的文本。故障段不交付，之前的输出保留到领取为止，换版和领取 `requests` 都不会清空它。试验输出只随分支命令返回。`invoke` 和回调入口在执行前检查传递挂起。

应用调用 `std.shell.write_save` 时，宿主用 `"saves"` 领取已提交的存档请求。宿主选择存储位置并负责写入。每项的 `issued` 和 `slot` 分别是票据绑定的槽和请求槽，`version`、`generation` 来自发出请求的工作。用实例身份、`commit` 和段内从 0 起的 `index` 区分不同请求。领取不会重复交付。恢复检查点后继续提交计数，复制检查点产生的不同实例应分别识别。

`snapshot` 是调用 `snapshot()` 当时捕获的 JSON 字符串，不含 `transient` 变量。原生交付的 `format` 为 `fauxsave-v1`，可以用 [v1 存档接口](../../vm/src/save.rs) 履行。参考执行的 `reference-values` 只提供值与定时动作供比对。票槽不符、快照失效或仍有无法保存的任务时只交付 `error`，`snapshot` 为空。故障段不产生请求，已提交工作不因写入失败而回滚。换版后仍能领取旧版请求，领取前不能生成检查点。分支没有存档模拟，尝试提交存档返回 `Unavailable`，不能提升。

无负载且没有回退表达式的枚举按声明顺序从零编号。例如 `enum Grade { Base, Plus }` 的 `Plus` 使用 `{"$tag":1}`。编号越界时拒绝接纳工作。其余和型按分支名和负载传递，例如 `{"Some":7}`。宿主回调也须按此约定交付结果。

函数返回值和 `read` 结果中每个实际存在的闭包以 `{"$closure":编号}` 表示，包括记录、数组、表和变体中的函数。宿主可把这个值传回同一实例签名相符的函数参数。编号在 `status.closures` 中可查，最后一个释放前阻止采用和导出。复制 JSON 不增加持有数，对同一编号只需 `release` 一次。释放后或传入另一实例时返回 `FAUX_STALE`。内部函数名和捕获环境不能代替编号。即使闭包和更新请求由同一次调用返回和提交，换版也会报告阻塞。空容器和不带闭包的分支不产生编号。

`status.stored_blockers` 和 `trial_status.stored_blockers` 按默认迁移规则列出持久根和组件里仍引用旧代码的闭包路径。查询本身不会产生闭包号。程序解除存储位置的绑定后，宿主已经读取的闭包仍单独出现在 `closures` 和 `blockers`。实际采用时按提交的迁移规则重新检查。

宿主闭包的阻塞信息保留交付时的位置和闭包号。例如 `pool::held.items[0]` 来自持久根，`2.sensor::Tag.notify` 来自出生号为 2 的对象，`closures::consume 参数[0].Some.items[0]` 来自外调实参。下标从 0 开始。释放原句柄、删除原数据或覆盖该位置不会自动释放已交付的闭包。

`roots` 返回 `version`、`generation`、`resources` 和 `entities`。例如 `resources["service::total"]` 是 `"i32"`，`entities["2"]["sensor::Reading"]` 是该组件的布局名。枚举不复制值、不登记引用。`snapshot` 返回同样路径的 `resources` 和 `entities` 值。每次取快照都要单独释放其中的闭包号。只查一项可用 `track` 和 `read`。这两个只读视图都不包含挂起栈或恢复计划。

注册与操作有不同寿命。宿主收件箱里的消息可以只保存注册号和实参。注册不持有旧程序，换版后第一次 `deliver` 会检查声明来源、同步约束、参数和返回值的全部嵌套布局。函数体被修订时仍按新逻辑执行。同名异源、入口撤下或嵌套布局改变时返回 `FAUX_STALE`。即使参数是空数组也会检查元素布局。只接受按值传参的独立同步函数，不能用消息携带旧闭包、帧快照或存档票。已接纳的异步操作使用 `begin` 和 `complete`，它们绑定原工作，未结算前阻塞换版。

同一份宿主库为 `begin`、`submit` 和所有宿主引用统一发号。编号不复用，也不保证连续。用闭包号 `cancel` 或用操作号 `release` 会返回 `FAUX_STALE`，原操作和引用保持有效。`begin` 的操作用 `complete` 交付，`submit` 的操作用 `poll` 领取。混用两种命令返回 `FAUX_INVALID`，`input` 为 `operation`，不结算原操作，也不中断排空。程序内部的 `std.io` 操作号只用于该实例的语言接口。

`status.operations` 列出操作号，`status.blockers` 的回调路径以 `#操作号` 结尾。`operation_details` 逐项列出 `id`、接纳代次 `generation`、回调入口 `entry`、种类 `kind` 和状态 `state`。`pending` 时仍可竞争取消。`claimed` 表示完成线程已取得续体，旧版仍受它阻塞，宿主应继续 `poll` 至收到结果。交付或成功取消后移除记录。种类取 `begin`、`read`、`write`、`exchange` 或 `clock`，不保留请求内容。

注册、句柄和借用只属于打开它们的实例。路径可以按顺序组合 `{"Field":"字段名"}`、`{"Case":"分支名"}`、`{"Index":0}` 和 `{"Key":"规范键名"}`。句柄不阻塞换版，兼容迁移时重绑。删除或重新构造位置后旧句柄返回 `FAUX_STALE`，仍须释放。借用固定当前布局，阻塞换版和导出程序，但业务可以继续更新数据。释放句柄不会替宿主结束借用。每个借用号都要单独调用 JSON `release` 命令，函数表中的 `release` 仍只释放本次调用的输出缓冲区。关闭实例时回收剩余引用。

对没有托管地址的外部资源，宿主可用 `hold_resource` 登记持有关系。持有期间正常接单，采用、导出和检查点等待所有持有者分别 `release`。排空中允许在途工作继续登记本代资源。已切换代次后再登记旧资源返回 `FAUX_STALE`。`status.external_resources` 按资源号列出代次和来源。实际资源由宿主自行关闭，在关闭后释放登记。

`status.borrows` 列出借用号，`borrow_details` 中每个 `id` 可查取得借用时的代次 `generation`、原句柄号 `handle` 和完整来源路径 `origin`。即使同一来源登记多份借用，或原句柄已释放，仍可逐项定位。

`migration` 接受与 [程序内请求和发布工具](../../examples/evolving/self_edit.md) 一致的操作数组。代次或版本不符返回 `FAUX_STALE`，还有回调在途时返回 `FAUX_BLOCKED`。转换函数在隔离会话中执行，故障时返回 `FAUX_FAILED`，旧实例的版本、代次和业务数据不变。若候选附有工程，故障说明给出候选程序的版本、工程修订和能定位到的文件行列。

`adopt` 收到的是可以跨实例使用的定义变更，在本次调用时以当前代次建立计划。若要拒绝期间发生过换版又回退的请求，用 `migrate` 并传入预期代次。只改代码时可传 `"migration":[]`。

`submit` 的回调签名为 `([i32], Text)`。字节取值 0 到 255，空错误文本表示成功。除读文件外，支持 `{"write":{"path":"data.bin","data":[1,2]}}`、`{"exchange":{"peer":"127.0.0.1:9000","data":[1],"timeout_ms":500}}` 和 `"clock"`。TCP 每次请求建一条连接，发完关闭写端，读到对端关闭，超时用于连接和各次读写。时钟返回 Unix 毫秒的十进制 ASCII 字节。操作在独立线程执行，结果在调用者轮询时交付。完成与取消只能有一个胜者，迟来的重复结算得到过期错误。已经提交到操作系统的请求可能在取消或关闭后完成。

`close` 解除所有未完成操作的回调，不等待远端回复。程序通过 `std.io` 发出的操作单独由程序管理。即使提交后调用方故障，仍可用 `pending_io()` 找到操作号，再用 `poll_io` 领取或用 `cancel_io` 取消。处置前，`status.blockers` 显示占用资源的操作名和编号，换版和导出都受阻。

`poll_io` 领取终态和 `cancel_io` 取消本地投递随本段托管写入提交。同段再查得到 `Unknown`，`pending_io` 也不再列出该编号。故障或工作取消则保留原操作，允许重试。如果回复在这期间到达，重试可以直接领取。成功提交会在处理本段的换版申请前释放资源。

可选的同步回调接收 `{"entry":"service::bonus","args":[1]}`，在返回前调用一次写入器复制结果 JSON。返回非零状态会让当前工作产生宿主故障，已提交给外部服务的动作不回滚。上下文仅借到本次 `call` 结束，写入器和目标仅在本次回调内有效。原生实例在自己的执行线程创建和释放。同步外部回调由发起调用的线程执行。外部线程可以使用同一实例，正在执行另一项同步工作时重入得到 `FAUX_BLOCKED`。调用方可在工作结束后再请求。

同一个泛型外调可以在旧机器码和新增代码中使用不同布局。执行器按本次调用的参数类型解码，按本次返回类型检查写回值。宿主仍收 `entry` 和 `args`。例如 [泛型回调测试](tests/generic_external.rs) 中，整数 `1` 与布尔 `true` 在同名入口分别往返。整数调用写回布尔值会产生 `FAUX_FAULT`，本段托管写入作废。

未拦截的无返回值外调和返回空记录的外调在本段提交后进入同一队列。`typed_requests` 和 `requests` 二选一按提交顺序取走，下一次领取为空。前者的 `layout` 包含 `params` 和 `result`，可区分 JSON 相同的参数或不同的空记录结果。例如 `{"args":[1],"call":"log::post","generation":1,"layout":{"params":["i64"],"result":"unit"},"version":"…"}`。即使工作提交时自行申请换版，或领取前撤下了外调声明，仍按发出时的版本解释布局。未领取的请求阻止保存检查点。

当不同签名的参数有相同的 JSON 表示时，可用函数表中的 `call_typed`。先检查 `api->size >= offsetof(FauxHostApi, call_typed) + sizeof(api->call_typed)`。旧版 `call` 的回调格式保持不变。新入口额外提供与[试验记录](../../examples/evolving/trial.md)相同的 `layout`，包括本次调用的具体参数和结果类型。以下两次外调都收到整数 1，[C 客户端](tests/abi.c)分别写回 5 和 2147483648。

```jsonl
{"entry":"service::reflect","args":[1],"layout":{"params":["i32"],"result":"i32"}}
{"entry":"service::reflect","args":[1],"layout":{"params":["i64"],"result":"i64"}}
```

宿主按当前版本的声明绑定 `std.io`、`std.tasks` 和 `std.program`。更改参数类型、返回类型或将有外部效果的操作声明为 `pure` 后，同名调用可由自定义回调接管。返回枚举可以新增分支，原服务会产生的每个分支及其负载都须保留。[契约测试](tests/service_contracts.rs)把 `write_file` 改为返回 `i32`，确认它不会写磁盘或产生操作号。缺少自定义回调时这次调用报告宿主故障。

外调传出的函数值也使用闭包编号。同步回调可以把对应的编号原样写回，在外层调用结束后再用 JSON `release` 释放。回调一旦收到了编号，即使程序稍后故障，宿主也要负责释放。没有同步处理器时，只有已提交请求才创建编号。它们在工作结算前开始阻止换版，通过 `"requests"` 取出后仍有效，寿命与输出缓冲区分开。

## 保留计划，等旧工作完成

`prepare` 使用与 `migrate` 相同的基础版本、预期代次和变更，可以省略 `migration`。准备在本次调用内完成，返回计划号。以下示例假定返回了 6。对一个实例可以准备多个候选。

| 请求 | 含义 |
| --- | --- |
| `{"plan":{"id":6}}` | 查看候选执行报告 `report` 及准备时看到的 `blockers` |
| `{"preview":{"id":6}}` | 隔离迁移并查看根与实体。候选里的闭包标为 `{"$closure":null}` |
| `{"adopt_plan":{"id":6}}` | 按现状尝试一次。成功返回新实例状态。阻塞后可在原代次重试 |
| `{"drain_plan":{"id":6,"timeout_ms":30000}}` | 暂停接纳新工作，按 30 秒的期限推进排空一步，已排空时尝试采用 |
| `{"drain_plan":{"id":6}}` | 沿用原期限继续一次 |
| `{"release":{"id":6}}` | 放弃计划。如果它正在排空，恢复接纳 |

`status.plans` 列出保留的计划号。将有效计划号交给另一实例会得到 `FAUX_INVALID`。仅准备时，计划采用边界上的最新值。显式预演成功后，期间的普通提交也会使该计划过期。宿主在命令结束时清理过期计划及其持有的执行器，之后查旧编号得到 `FAUX_STALE`。采用任一候选会使同代的其他计划都过期。

`drain_plan` 每次返回都释放 C 调用栈。成功返回的状态若有 `draining:6`，说明仍在等待。此时 `invoke`、`work`、`begin`、`submit`、`deliver` 和宿主新提交的其他有效采用命令返回 `FAUX_BLOCKED`。过期迁移和过期分支仍返回 `FAUX_STALE`，其他实例的活计划返回 `FAUX_INVALID`，基础版本不符的定义变更返回 `FAUX_CONFLICT`。其他线程可以在两次调用之间用 `complete` 或 `poll` 交付已接纳的旧回调，也可以取消操作或释放借用。宿主准备好后再轮询。成功采用时，`draining` 为空、发布代次加一。

已接纳的旧回调仍可启动结构化子任务并申请自更新。等这项工作的子孙都退出，程序内的申请只尝试一次。如果它先采用，本轮宿主计划失效，轮询得到 `FAUX_STALE`。如果宿主仍持有回调传出的闭包，程序内申请得到 `Blocked`。宿主可在排空期间用 `requests` 领取请求、用 `release` 释放闭包，再继续轮询原计划。两种顺序见[交错测试](tests/handles.rs)。

期限包含迁移，从第一次轮询使用单调时钟计算，不能在等待中重设。没有后台重试。超时后下一次接单不再受本轮排空阻塞。如果下一次调用就是继续排空，返回 `FAUX_BLOCKED` 和超时原因。此前已提交的旧工作和仍有效的计划保留。恢复故障或迁移失败也会结束本轮排空。在两次轮询之间用 `drain`、`complete` 或 `poll` 恢复旧工作时同样适用。已交付给回调的操作号不会再次结算。修正条件后可用有效的计划号和新期限重新排空。

## 分支试验

`trial` 请求含当前 `generation`、绑定基础版本的 `change`，以及可选的 `migration` 和 `replay` 数组。已有计划时可用 `{"trial_plan":{"id":5,"replay":[]}}` 直接试验该候选和迁移。这样，无文本前端的应用也能试验通过 `prepare_project` 接收的工程。两种请求都返回分支号。`status.trials` 列出尚未释放的分支。每个分支有独立的托管状态、工作队列和操作号。分支里的 `std.io` 与其他外调只能读记录，不能调用在线宿主。

`trial_status` 保留开始试验时的线上版本 `base_version`、线上代次 `base_generation` 和原候选版本 `candidate_version`。`version` 与 `generation` 随分支实际运行的版本变化。附带工程时，`baseProjectRevision`、`candidateProjectRevision` 和 `projectRevision` 分别对应初始线上版本、原候选和分支当前版本。分支自行换版后，宿主仍可查到原候选的版本号，失效的试验计划不再保留它的可执行代码。

| 请求 | 含义 |
| --- | --- |
| `{"trial_work":{"id":4,"entry":"service::external","args":[]}}` | 在分支接纳工作，按 `work` 的格式返回，另附 `output` |
| `{"trial_drain":{"id":4}}` | 推进分支一次，返回分支状态及本次输出 |
| `{"trial_status":{"id":4}}` | 取分支程序、分支代次、剩余记录数 `remaining`、阻塞者和闭包号 |
| `{"trial_report":{"id":4}}` | 查询分支当前的执行计划 |
| `{"trial_inspect":{"id":4,"name":"service::step"}}` | 在分支的当前版本查询定义。省略 `name` 时查看分支的程序目录 |
| `{"trial_frames":{"id":4,"region":"service::step"}}` | 按分支当前执行计划查展开帧。返回的 `executionId` 与该分支报告的 `execution_id` 一致 |
| `{"trial_roots":{"id":4}}` | 取分支当前根和组件的布局名，不登记闭包号 |
| `{"trial_snapshot":{"id":4}}` | 复制分支的持久根和实体，函数值转为分支内的闭包号 |
| `{"trial_release":{"id":4,"closure":8}}` | 释放分支中的闭包 |
| `{"promote":{"id":4}}` | 复核原计划并对线上最新状态重做迁移，返回在线实例状态 |
| `{"release":{"id":4}}` | 回收分支及所有剩余分支内引用 |

`replay` 按以下格式依次给出外部请求与应答。

```json
[
  {"entry":"std.io::write_file","args":["data.bin",[65,66]],"result":{"Ok":{"Ok":17}}},
  {"entry":"std.io::poll_io","args":[17],"result":{"Ok":{"Ok":[]}}},
  {"entry":"service::bonus","args":[11],"result":{"Err":"offline"}}
]
```

最外层 `Ok` 表示宿主成功交付一个符合当前签名的值，`Err` 表示已发生的外部故障，故障记录也只消费一次。业务错误放在 `Ok` 内。缺记录、次序或实参不符、返回布局不符、试图从记录复制旧函数值或 `unique struct` 时返回 `FAUX_UNAVAILABLE`，后续不会再推进或采用这份试验。可以另开分支重试。分支自行换版或在线实例已换版时 `promote` 返回 `FAUX_STALE`。采用不会把分支写入覆盖到线上，也不会自动释放分支。C11 测试中的 `tests/trial.sh` 根据 `release change` 的输出生成完整请求。

同名泛型外调有多种具体签名时，记录还需要 `layout`。通过 `inspect` 或 `trial_inspect` 查询外调声明，`externalLayouts` 列出该版本各调用点使用的参数与结果布局。以下两条记录只适用于先调用整数宽度为 32 位的版本，再调用 64 位版本的情况。

```json
[
  {"entry":"calc::external","args":[1],"layout":{"params":["i32"],"result":"i32"},"result":{"Ok":5}},
  {"entry":"calc::external","args":[1],"layout":{"params":["i64"],"result":"i64"},"result":{"Ok":6}}
]
```

结果是宿主故障时同样核对签名。当前版本只有一种调用布局时可以省略 `layout`，给出后仍须匹配。分支自行换版后，按新版本的调用点重新检查剩余记录。

对含有具名记录、枚举或登记编号的调用，`typed_requests`、`call_typed` 和 `externalLayouts` 还会提供 `layout` 中的 `schema` 标识。录制时保留整个 `layout` 对象。重放核对发送时的声明来源和参数、结果可达的布局。即使两个版本的实参都写成 `{"$tag":0}`，枚举次序变化也会使旧记录失效。只改无关函数体仍可重放。为兼容已有模拟，未携带 `schema` 的输入按候选中的布局名和值检查，不能用来验证旧声明的来源。
