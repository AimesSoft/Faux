# 两种工作的换版边界

[计数器](counter.fox) 用 `std.edit` 修改函数体，再单独修改一处调用。[测试](../../native/tests/typed_edit.rs) 在参考执行器和两种原生配置中核对累计值、版本和请求状态。

```sh
cargo test --locked --offline --manifest-path native/Cargo.toml --test typed_edit
```

另见[一个会给自己加分的程序](self_edit.md)，使用原生发布物演示程序内变更、重启和再发布。[读数换算试验](trial.md)在不同分支重放外调并用线上最新数据采用新规则。

[随应用发布的源码工程](project_cli.md)演示签出文件、直接修改服务规则、让程序修改同一函数，以及从新发布物恢复状态后继续编辑。

[可选注册项和自定义声明](rules/README.md) 演示如何在没有初始工程的情况下添加、修订和撤下规则，并反查其登记来源和使用位置。

在仓库根目录执行以下命令。`--no-default-features` 只内嵌通用标准库。前两条命令只需参考执行器，后两条需要本机 clang 和 LLVM JIT。

```sh
cargo run --locked --offline --manifest-path pipeline/Cargo.toml --no-default-features --example frameworks
cargo test --locked --offline --manifest-path pipeline/Cargo.toml --no-default-features --test frameworks
cargo run --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --example frameworks
cargo test --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --test frameworks
```

[宿主](host.rs) 将每一版编码成发布物，再从发布物装入下一份扩展。两个程序只引入核心库，没有系统、阶段或帧循环。[参考宿主](../../pipeline/examples/frameworks.rs) 使用 `Release::instantiate`，[原生宿主](../../native/examples/frameworks.rs) 使用 `Executable::build_program`。两者都直接传入函数名和参数。原生示例依次运行 AOT 加解释增量和 AOT 加 JIT 两种配置，每次工作和换版后与参考实例核对返回值、状态根、完整模块和发布代次。

[服务](service.fox) 在本机的一条长连接上接收三行消息。已接纳的请求持有旧版回调，采用会报告阻塞。宿主处理完这条消息后重试成功。留在套接字里的消息分别由下一版处理。[第一份扩展](rule.fox) 增加解析规则，[第二份扩展](correction.fox) 只改这条规则里的一次调用。累计值依次为 1、3、8。[程序内的重绑示例](rebind.md)再把一次调用拆成两次，从冲突报告里选择作用位置。

[面板](panel.fox) 使用带稳定标识的组件，点击携带显示代次和目标标识。[检查器](inspector.fox) 给现有状态增加默认宽度。组件在显式重建时出现。[紧凑布局](compact.fox) 移除正在拖动的组件，重建会取消拖动并保留仍存在的输入框和选中项。原位置上的新组件不接受旧点击。示例在内存中检查布局和事件，不需要窗口系统。

`delayed_panel` 在同一实例上重建面板，手动控制画面交付顺序。程序采用第 1 版后，屏幕仍显示第 0 版。第 2 版先完成时，宿主显示第 2 版，丢弃随后交付的第 1 版。宿主直接用画面中的组件列表判断点击目标。同一版内每次重建也有独立序号。新画面等待交付时暂停接收点击，呈现后拒绝旧画面的点击。

每次重建都创建独立的请求对象，画面和点击共同持有它。面板卸下再挂载时，即使程序代次和序号都与上一次相同，宿主也会拒绝上一次的点击和迟到画面。示例还通过丢弃一次绘制结果模拟绘制失败，保留原画面并暂停接收输入，直到重试成功。

## 单独调用普通函数

命令行和浏览器的源码运行器都能传入实参。下面两次运行各从新实例开始。第一条命令返回 1，第二条加载扩展后返回 2。

```sh
cargo run --locked --offline --manifest-path compiler/Cargo.toml --no-default-features -- run examples/evolving/service.fox --call service::receive --args '["one"]'
cargo run --locked --offline --manifest-path compiler/Cargo.toml --no-default-features -- run examples/evolving/service.fox --mod examples/evolving/rule.fox --call service::receive --args '["two"]'
cargo test --locked --offline --manifest-path compiler/Cargo.toml --no-default-features --test host_calls
```

用[浏览器入口](../../compiler/web/src/handler.rs)在同一实例上依次发送以下请求。两次 `call` 返回的 `result` 分别为 2 和 5。快照中的 `resources.total` 是 5，`frame` 仍为 0。

```jsonl
{"op":"load","files":[{"path":"counter.fox","text":"module counter : sim\nvar total: i32 = 0\nfn add(n: i32) -> i32 { total += n; total }"}]}
{"op":"call","entry":"counter::add","args":[2]}
{"op":"call","entry":"counter::add","args":[3]}
{"op":"snapshot"}
```

同步调用按声明顺序提供全部值参数。参数校验失败不进入函数，执行故障撤销本次写入。浏览器回复保留 `errors`，并在 `fault` 中给出调用故障的种类和语义位点。若函数经子句可能让出，需从支持挂起恢复的宿主调用。

默认构建保留原有的模块和顺序。关闭 `embedded-game` 后，编译器不嵌入 `game`、`shell`、`assets`、`channel`、`tide`、`voxel`、`worldgen`、`motion`、`canvas`、`rig`、`cloth` 和 `toys`。需要其中某个库时可以把对应文件作为输入。嵌入编译器的宿主还可以用 `faux::library::complete_from` 指定自己的标准库目录。调用方的源文件优先，剩下的引入按目录顺序补齐，包含传递依赖。

要验证这些库文件都不存在的情况，在仓库根目录运行以下命令。需要 Python 3、离线 Cargo 缓存、本机 clang 和 LLVM JIT。

```sh
CC=clang python3 examples/evolving/verify_core.py
```

[检查脚本](verify_core.py)只在临时目录复制所需源码，略去以上 12 个库和图形外壳。它检查源码与浏览器调用、文档的接口链接、发布依赖、中间层构形与求值、VM 差分、参考与原生框架、运行中的自修改命令、宿主测试以及三种 C 客户端。另有六个测试目标同时包含普通程序和适配器用例。脚本在剥离后编译完整目标并执行普通用例，覆盖泛型修订、故障来源、集合与扩展字段、制品重开等。完整回归仍执行兼容用例，运行时从工作区读取真实的调度协议、外壳声明和图形用例。源码运行器和执行形仍保留组件、系统、帧与事件的兼容实现。

## 注册消息入口与重建闭包

[接收器](receiver.fox) 把校准参数保存为普通记录。宿主用 [C 函数表](../../runtime/host/README.md) 的 `register` 登记 `receiver::receive` 及其 `i32 → i32` 签名。每次接纳消息，`receive` 都调用 `rebuild`，用当时的校准记录构造闭包。宿主只保留注册号和消息值。直接登记包含函数值的消息会失败。

校准偏移为 7 时，两条消息都带输入 5。其中一条以 `begin` 接纳，另一条仍在收件箱里。程序通过 `std.program` 查询放大公式，将其结构化函数体移植到 `rebuild`。旧回调还在等待，第一次请求得到 `Blocked`。宿主用 `complete` 完成旧操作，得到 12。再次请求才得到 `Adopted`。随后用原注册号 `deliver` 第二条消息，得到 17。把校准偏移改为 1 后再投递，得到 11。

以下命令分别运行三种执行方式的宿主回归和参考执行器上的 C11 客户端。回归还会导出修改后的程序，重新打开后传入校准参数并复核放大公式。

```sh
cargo test --locked --offline --manifest-path runtime/host/Cargo.toml --test self_edit a_registered_listener
CC=clang sh runtime/host/test-c.sh
```

## 程序发起的 I/O

[io.fox](io.fox) 使用 [std.io](../../std/io.fox) 提交文件、TCP 和时钟操作。使用以下命令可交互查询一次时钟。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
tool="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
"$tool" --cache "$work/cache" build "$work/app" examples/evolving/io.fox
"$tool" run "$work/app"
```

在同一进程中逐行输入以下操作。

```jsonl
{"op":"call","entry":"client::time"}
{"op":"call","entry":"client::pending"}
{"op":"call","entry":"client::result","args":[1]}
```

初次提交返回 `{"Ok":1}`。若结果为 `{"Pending":1}`，稍后用同一编号再次领取。成功时得到十进制 Unix 毫秒数的 ASCII 字节，失败时返回 `Error` 和原因。已领取的编号再次查询为 `Unknown`。未结算的编号可用 `client::pending` 查到，阻止换版与检查点。检查点保留已分配的最大编号。

`client::save` 和 `client::load` 使用路径和字节数组。字节用 0 至 255 的 i32 表示。`client::send` 接收 IP 地址和端口，向对方写入 PING，关闭写侧后读至连接结束。连接和每次读写分别设超时。`client::cancel` 与完成竞争，完成先到便直接返回结果，取消先到则返回 `Cancelled`。操作系统可能仍会完成已发出的请求。托管工作失败后，可通过待领取编号核对外部结果。试验分支只能使用模拟或重放。

```sh
cargo test --locked --offline --manifest-path native/Cargo.toml --test live_io
cargo test --locked --offline --manifest-path runtime/host/Cargo.toml --test external
```

## 从累计和改为统计中位数

[第一版](totals.fox) 只保存累计和。输入 `[1,3,3]` 和 `[0,2,5]` 的累计和相同，但中位数分别是 3 和 2。自动继承和直接改名都会阻塞，旧实例仍可继续收数。[第二版](history.fox) 的迁移函数 `stream::start_window` 保留原来的累计和，明确从换版后第一笔样本开始统计中位数。空窗口返回 `none`。函数返回中位数的两倍，以便精确表示半个单位。

[宿主](../../native/examples/history.rs) 在参考执行器和两种增量配置中应用同一变更，并让全量重编译的原生版本从换版后的检查点继续。逐次输入 11、−5、1、4 时，累计和依次为 18、13、14、18，新窗口的中位数依次为 11、3、1、2.5。运行示例和回归测试均需要本机 clang 和 LLVM JIT。

```sh
cargo run --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --example history
cargo test --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --test history
```

## 程序发起的子任务

[tasks.fox](tasks.fox) 用 [std.tasks](../../std/tasks.fox) 在提交时启动子任务。每项任务复制 JSON 数组中通过类型检查的实参，调用一个普通函数或任务。子任务可以继续创建子任务，也可以多次挂起。每次让出和正常返回时分别提交。父项等到子孙全部退出才能领取结果。若子项失败或取消，父项也会报告失败或取消，已提交的段保留。故障会撤销当前段的启动、取消和领取。再次查询已领取的结果得到 `Unknown`。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
tool="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
"$tool" --cache "$work/cache" build "$work/app" examples/evolving/tasks.fox
"$tool" --profile interpreter run "$work/app" <<'JOBS'
{"op":"call","entry":"batches::revise"}
{"op":"call","entry":"batches::status"}
{"op":"drain"}
{"op":"snapshot"}
{"op":"drain"}
{"op":"call","entry":"batches::status"}
{"op":"call","entry":"batches::result","args":[1]}
{"op":"call","entry":"batches::result","args":[2]}
{"op":"call","entry":"batches::submit"}
{"op":"drain"}
{"op":"call","entry":"batches::value"}
JOBS
```

支持 LLVM ORC 的平台可把 `interpreter` 换成 `jit`。两种配置先收到编号 1 和换版状态 `Pending`。第一次排空后，快照列出从 revise 到 submit 再到 add 的阻塞链。第二次排空后才切到代次 1。1 号任务返回 2 号任务的编号，2 号任务按旧公式加 3。再次提交后按新公式加 7，总值为 10。未结束的任务阻止保存检查点，未领取的终态随检查点恢复。

### 放弃不需要的返回值

长期运行的服务如果只关心累计值，可以调用 `batches::submit_untracked_result`。它提交任务后立刻用 `forget_child` 放弃该编号的结果。任务照常执行，换版仍等它和子孙结束，故障和取消仍传给父项。也可以用 `batches::forget` 释放已结束任务的结果。

放弃和领取一样随本段提交，故障会撤销。放弃后 `poll_child` 返回 `Unknown`，再次放弃返回 `false`。在途任务仍可用原编号取消。以下命令从新实例开始，两次调用分别返回 `true` 和 `3`，最后查 1 号结果得到 `Unknown`。

```sh
"$tool" --profile interpreter run "$work/app" <<'JOBS'
{"op":"call","entry":"batches::submit_untracked_result"}
{"op":"drain"}
{"op":"call","entry":"batches::value"}
{"op":"call","entry":"batches::result","args":[1]}
JOBS
```

### 取消一个挂起的子任务

继续使用上面构建的初版，重新启动两个进程。给 paused 增加一个调用下层的子句，同时启动两份计算。

```sh
cat >"$work/slow.jsonl" <<'JOBS'
{"op":"prepare","change":[{"add":"module adjustment : sim\npatch delta on batches.paused { around(n) { next(n+1) + 7 } }"}]}
{"op":"adopt"}
{"op":"call","entry":"batches::submit_slow"}
{"op":"call","entry":"batches::submit_slow"}
{"op":"drain"}
{"op":"drain"}
{"op":"snapshot"}
{"op":"call","entry":"batches::cancel","args":[2]}
{"op":"drain"}
{"op":"drain"}
{"op":"call","entry":"batches::result","args":[1]}
{"op":"call","entry":"batches::result","args":[2]}
{"op":"drain"}
{"op":"call","entry":"batches::result","args":[1]}
{"op":"call","entry":"batches::value"}
JOBS
for mode in interpreter jit; do
    "$tool" --profile "$mode" run "$work/app" "$work/slow.jsonl"
done
```

快照中两条路径各有独立的 relay、paused 和下层，已提交的总值是 2。取消 2 号后，第一次查询分别得到 `Pending` 和 `Cancelled`。再排空一步，1 号完成。保存的参数是 4，恢复后加 2，再记入总值，得到 8。子句给结果加 7，relay 再加 10，所以领取到 `{"Done":"25"}`。尚有普通队列工作时，调度器在该队列和就绪子任务之间轮流推进。

### 在取消时结算 I/O

[采样任务](cleanup.fox) 在第一次让出前提交时钟操作，用 `on_cancel` 登记操作号和关闭函数。只允许当前子任务登记能同步调用的公开函数，参数以 JSON 数组按值复制。注册失败返回 `false`，示例会立即关闭操作。登记随当前段提交。任务正常返回时自行清理。

取消后先等子孙退出，再按登记的逆序在原版逐个运行清理函数。每次清理独立提交。一次清理故障只撤销这一段，后续清理照常，任务和上层都能领取首个故障。清理期间不能给自己再次登记。清理函数启动的子项也须退出才能结束该工作。已经发出的文件或网络请求仍需由应用核对。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
tool="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
"$tool" --cache "$work/cache" build "$work/app" examples/evolving/cleanup.fox
cat >"$work/jobs" <<'JOBS'
{"op":"call","entry":"sampling::revise"}
{"op":"drain"}
{"op":"call","entry":"sampling::stop","args":[1]}
{"op":"drain"}
{"op":"snapshot"}
{"op":"call","entry":"sampling::pending"}
{"op":"call","entry":"sampling::status"}
{"op":"drain"}
{"op":"call","entry":"sampling::pending"}
{"op":"call","entry":"sampling::result","args":[1]}
{"op":"call","entry":"sampling::status"}
{"op":"call","entry":"sampling::spent"}
{"op":"call","entry":"sampling::launch"}
{"op":"drain"}
{"op":"drain"}
{"op":"call","entry":"sampling::spent"}
JOBS
for mode in interpreter jit; do
    "$tool" --profile "$mode" run "$work/app" "$work/jobs"
done
```

第二次排空后，快照同时列出操作号 1 和清理入口 `sampling::close`。此时 `pending` 返回 `[1]`，换版仍为 `Pending`。第三次排空按旧价记入 1，操作表变空，任务结果为 `Cancelled`，换版得到 `Adopted`。第二个任务正常返回，用新价 5 结算，总数为 6。

## 修改模块内部函数

[计价库](quote.fox) 的 `quote::adjust` 只在库内参与普通名字查找。库可以把它作为函数值交给使用者。[修订模块](reprice.fox) 查询私有声明，将自己的一个函数体移入库中，随后给这个内部函数增加子句。移入的 `unit` 按计价库的作用域绑定为 1。修订模块中同名常量的值为 100。

在仓库根目录执行以下命令，两种配置各运行一个新实例。

```sh
work=$(mktemp -d)
run_quote() {
    cargo run --quiet --locked --offline --manifest-path native/Cargo.toml \
        --bin faux-live -- --cache "$work/cache" "$@"
}
run_quote build "$work/initial" examples/evolving/quote.fox --mods examples/evolving/reprice.fox
for profile in interpreter jit; do
    run_quote --profile "$profile" run "$work/initial" <<'JSON'
{"op":"call","entry":"reprice::visibility"}
{"op":"call","entry":"reprice::update"}
{"op":"call","entry":"reprice::status"}
{"op":"call","entry":"reprice::bonus"}
{"op":"call","entry":"reprice::status"}
{"op":"call","entry":"reprice::indirect","args":[1]}
{"op":"call","entry":"quote::total","args":[1]}
JSON
done
```

七行 `result` 依次是 `"true"`、2、`"Adopted"`、3、`"Adopted"`、7、7。两次发起请求的工作各返回修改前的值。最后两次分别用函数值和普通调用取得同一结果。[交付测试](../../native/tests/visibility.rs) 还在删除编译缓存后装入发布物，再把最终版本重建为全量原生，比较四组输入。
