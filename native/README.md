# LLVM 原生后端（`native/`）

`faux-native` 把执行形降级为 LLVM IR 和原生区域，生成选版前提。应用通过 `delivery::Executable` 构建或装入完整发布物，通过 `delivery::Instance` 调用和采用新版本。`regionlab/` 复用代码生成器测算区域切分和版本体积。

## 活实例与换版

`faux-live` 可以运行、检查、预演和采用变更，导出新发布物，或从排空后的检查点恢复。见[程序自己发起更新](../examples/evolving/self_edit.md)、[按已安装组件迁移与回滚](../examples/evolving/sensors.md)和[迁移操作表](../pipeline/README.md#给活动实例迁移数据)。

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

修改后程序的性能和复现步骤见 [演化成本实验](../bench/evolution/README.md)。
