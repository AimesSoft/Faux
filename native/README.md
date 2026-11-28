# LLVM 原生后端（`native/`）

本目录实现从执行形到 LLVM IR 的原生代码后端（`faux-native`），负责生成封闭与允许打补丁的原生区域、输出前提事实记录，以及将完整程序降级并链接为原生代码运行。

## 与其他目录的关系

- 依赖 `exec/`、`pipeline/` 与 `runtime/`，并以 `compiler/` 的参考解释器和 `exec/` 的安全解释器作为逐帧对照裁判。
- `regionlab/` 复用本目录的代码生成能力测算区域切分与版本体积。

## 构建与运行

在本目录运行契约、分层调用、数值、恢复与表现域测试：

```sh
cargo test
```

生成原生区域 IR 与前提记录：

```sh
cargo run --release --bin faux-native -- sealed-only arm64-apple-darwin generated/sealed-only
cargo run --release --bin faux-native -- patch-capable arm64-apple-darwin generated/patch-capable
```

运行完整程序的原生差分验证（需先构建对应二进制及本机 LLVM / Xcode 工具链）：

```sh
python3 native/program_verify.py
python3 native/demo_verify.py
```

## 当前状态

允许打补丁与封闭编译在原生区域上已生成逐字节相同的优化后 IR 和机器码。去掉一个使用任务挂起的系统后，示范游戏的原生代码已与安全解释器逐帧一致；含任务挂起的完整版本尚未完成。iOS arm64 的目标文件与可执行文件已生成，尚未在真机上运行。整帧耗时受运行时拖累，尚未优化。详细进度见 [docs/src/status.md](../docs/src/status.md)。
