# 两种工作的换版边界

另见[一个会给自己加分的程序](self_edit.md)，使用原生发布物演示程序内变更、重启和再发布。

[可选注册项和自定义声明](rules/README.md) 演示如何在没有初始工程的情况下添加、修订和撤下规则，并反查其登记来源和使用位置。

在仓库根目录执行以下命令。`--no-default-features` 可让编译器不内嵌 `std.game`。前两条命令只需参考执行器，后两条需要本机 clang 和 LLVM JIT。

```sh
cargo run --locked --offline --manifest-path pipeline/Cargo.toml --no-default-features --example frameworks
cargo test --locked --offline --manifest-path pipeline/Cargo.toml --no-default-features --test frameworks
cargo run --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --example frameworks
cargo test --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --test frameworks
```

[宿主](host.rs) 将每一版编码成发布物，再从发布物装入下一份扩展。两个程序只引入核心库，没有系统、阶段或帧循环。[参考宿主](../../pipeline/examples/frameworks.rs) 使用 `Release::instantiate`，[原生宿主](../../native/examples/frameworks.rs) 使用 `Executable::build_program`。两者都直接传入函数名和参数。原生示例依次运行 AOT 加解释增量和 AOT 加 JIT 两种配置，每次工作和换版后与参考实例核对返回值、状态根、完整模块和发布代次。

[服务](service.fx) 在本机的一条长连接上接收三行消息。已接纳的请求持有旧版回调，采用会报告阻塞。宿主处理完这条消息后重试成功。留在套接字里的消息分别由下一版处理。[第一份扩展](rule.fx) 增加解析规则，[第二份扩展](correction.fx) 只改这条规则里的一次调用。累计值依次为 1、3、8。

[面板](panel.fx) 使用带稳定标识的组件，点击携带显示代次和目标标识。[检查器](inspector.fx) 给现有状态增加默认宽度。组件在显式重建时出现。[紧凑布局](compact.fx) 移除正在拖动的组件，重建会取消拖动并保留仍存在的输入框和选中项。原位置上的新组件不接受旧点击。示例在内存中检查布局和事件，不需要窗口系统。

## 程序发起的 I/O

[io.fx](io.fx) 使用 [std.io](../../std/io.fx) 提交文件、TCP 和时钟操作。使用以下命令可交互查询一次时钟。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
tool="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
"$tool" --cache "$work/cache" build "$work/app" examples/evolving/io.fx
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

[第一版](totals.fx) 只保存累计和。输入 `[1,3,3]` 和 `[0,2,5]` 的累计和相同，但中位数分别是 3 和 2。自动继承和直接改名都会阻塞，旧实例仍可继续收数。[第二版](history.fx) 的迁移函数 `stream::start_window` 保留原来的累计和，明确从换版后第一笔样本开始统计中位数。空窗口返回 `none`。函数返回中位数的两倍，以便精确表示半个单位。

[宿主](../../native/examples/history.rs) 在参考执行器和两种增量配置中应用同一变更，并让全量重编译的原生版本从换版后的检查点继续。逐次输入 11、−5、1、4 时，累计和依次为 18、13、14、18，新窗口的中位数依次为 11、3、1、2.5。运行示例和回归测试均需要本机 clang 和 LLVM JIT。

```sh
cargo run --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --example history
cargo test --locked --offline --manifest-path native/Cargo.toml --no-default-features --features faux-vm/count --test history
```

## 程序发起的子任务

[tasks.fx](tasks.fx) 用 [std.tasks](../../std/tasks.fx) 在提交时启动子任务。每项任务复制 JSON 数组中通过类型检查的实参，调用一个不挂起的普通函数。子任务有独立的提交边界，可以继续创建子任务。父项等到子孙全部退出才能领取结果。若子项失败或取消，父项也会报告失败或取消，已提交的段保留。故障会撤销当前段的启动、取消和领取。再次查询已领取的结果得到 `Unknown`。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
tool="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
"$tool" --cache "$work/cache" build "$work/app" examples/evolving/tasks.fx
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
