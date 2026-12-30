# Faux 一致性测试集

本目录包含按主题分布的独立一致性测试用例，涵盖 `control`、`data`、`domains`、`frames`、`functions`、`game`、`general`、`numbers`、`patches`、`queries`、`shell`、`tasks`、`values` 目录，用于检验不同编译器或执行引擎的可观察行为是否一致。

## 运行方式

驱动脚本不会自动编译被测实现。完整测试包含多次操作同一会话的用例，需要 `fauxc` 和 `faux-web` 导出的会话动态库。以 Linux 为例，在仓库根目录运行下面的命令。

```sh
cargo build --locked --offline --release --manifest-path compiler/Cargo.toml -p faux -p faux-web
python3 conformance/run.py
```

默认使用 `CARGO_TARGET_DIR` 下的 `release/fauxc`，未设置时从 `compiler/target` 查找。会话库取编译器同目录的 `libfaux_web.so`（macOS 上为 `libfaux_web.dylib`，Windows 上为 `faux_web.dll`），也兼容省去 `_web` 的旧文件名。只跑不涉及 `control.json` 的用例时，构建 `fauxc` 即可。

关闭默认特性后，用 `--runner` 为命令行和内置会话驱动显式提供运行器。两者使用同一份源码。没有可选库的源码树也能单独执行 `general/*`。

```sh
cargo build --locked --offline --release --manifest-path compiler/Cargo.toml -p faux -p faux-web --no-default-features
python3 conformance/run.py --runner std/game.fox
python3 conformance/run.py 'general/*'
```

还可选取用例或指定其他实现和会话驱动。

```sh
python3 conformance/run.py 'queries/*' --runner std/game.fox
python3 conformance/run.py --fauxc /path/to/another/fauxc --session-driver /path/to/session-adapter
```

超时、崩溃、未匹配到任何用例或观察结果不符时返回非零退出码。脚本的进程超时属于测试失败，不等同于运行规范中的外壳放弃（`abandoned`）。

除参考解释器外，本测试集也被 `pipeline/compare.py`（装载管线逐帧对照）、`formal/samples/emit_compare.py`（Lean 4 核心形参考实现对照）、`native/program_verify.py`（LLVM 原生后端对照）和 `formal-front/compare.py`（Lean 4 对照前端）复用。前三个对照脚本和 `conformance/compare_core.py` 也接受 `--runner std/game.fox`。运行 `pipeline/compare.py` 核对现有二进制时加 `--no-build`，防止自动重建覆盖所选配置。Lean 对照限于参考实现已定义的子集。

## 用例目录与契约格式

每个用例目录是一个完整程序。驱动按固定顺序传入显式提供的运行器（如有）、`std/core.fox`、`std/shell.fox`（如存在）、`host.fox`、按文件名排序的 `--mod mod_*.fox`，再附带 `run.txt` 里的单行参数（按 shell 词法切分，不经过 shell 执行）。默认构建的编译器和会话库按引入关系补齐内嵌模块。

`expect.txt` 为 JSON，只声明必须满足的可观察契约，不比对整段标准输出：

- `{"reject": ["host.fox", 5, "overlap"]}`：构建阶段拒绝，且至少有一条诊断匹配指定源文件、1 起算行号和错误类别；不约束首诊断顺序、列号和具体中文文案。
- `{"frame": 1, "fields": {"resources.out.n": 7}}`：正常运行并提交 1 帧，指定路径字段与预期相等。
- `{"frame": 0, "fault": "divide-zero", "fields": {"resources.out.n": 0, "events": []}}`：第 0 帧触发故障并停在帧首，提交帧号与故障帧号都必须匹配；`abandoned` 表示外壳超过整帧上限而放弃，与模组燃料耗尽不同。

字段路径支持点分访问与数组下标；数组比较区分长度和元素顺序，布尔值不与整数相等。`saves` 核对帧提交后实际履行的存档槽序列，不看提交前的待履行意图。当前 `fauxc` 尚未输出统一错误码，`run.py` 的适配层将诊断与故障文案归类为短码；其他后端可以直接返回相同短码，或在适配层映射自己的诊断输出。

## 单会话控制用例

三条 `frames/*/control.json` 用例（`load-atomic`、`ready-retry`、`retry-input`）在同一会话内连续执行检查点建立、`retry`、预期失败的 `bad-load` 与 `snapshot` 读取。由于命令行工具目前没有交互式会话命令，`session.py` 在独立子进程中通过标准库 `ctypes` 调用同版本共享库的公开请求 ABI 完成核对（可用 `--session-lib` 指定库路径）。

测试其他后端时，可通过 `--session-driver` 指定适配器。它只接收用例目录路径，自行选择运行器，输出初始检查点以及每次 `retry`/`snapshot` 后的状态组成的 JSON 数组。这类用例不能用重启进程代替会话内重试。

## 语义依据与测试约定

各用例对照 `spec/` 的核心条文（值与位置 A-1～A-4、所有权 B、织入 W、阶段构建 S、运行器与外壳 R）及 `lang/语言设计.md` 第八、九节编写：

- `fuel-*` 按当前参考运行器的局部计量配置（每帧 5,000,000 单位）编写，跨引擎比对时需使用相同配置。
- `event-*` 按 R-4 检验段末公开可见性。
- 字面量范围用例按“目标类型不可表示即拒绝”检验；元组构造按各分量接收期望类型检验。
