# Faux 性质测试与语义回归

本目录包含用 Rust 写的性质测试程序 `faux-properties`（`src/main.rs`、`src/live.rs`、`src/syntax.rs`）、位置失效测试程序 `places`（`src/bin/places.rs`），以及带进程隔离与超时控制的驱动脚本（`campaign.py`、`syntax_campaign.py`、`loader.py`），用于检验编译拒绝诊断、重放确定性、故障回滚重试、位置失效、可交换补丁顺序无关性以及语法解析稳定性。

## 检查内容

`faux-properties` 提供四种运行模式：

1. **批量种子模式**（`faux-properties <起始种子> <数量>`）：按种子生成合法程序与 8 类故意破坏的程序，覆盖模块、结构、枚举、模块状态、组件、函数、系统、任务、查询、表达式补丁、枚举扩展及 `docs/src/tour/values-and-variables.md` 的首个代码块。对错例检查编译拒绝且每条诊断都包含有效文件、行号、列号和消息；对合法用例两次独立编译装载并推进 40～128 帧，校验逐帧快照逐字节一致；触发运行时故障时校验状态回到帧首（比较快照时只排除 `fault` 字段）且原样重试得到完全相同的故障快照。
2. **活跃场景模式**（`faux-properties live <种子>`）：基于 `src/live.fox` 与 `src/layers.fox` 构造带非空实体集的场景，覆盖组件增删、实体销毁与重生、`events::<...>()` 消费、多阶段数据生成、`yield` 任务、`schedule` 动作以及多层补丁，推进 40～128 帧并检验三组等价关系：
   - 仅本体、本体加空模组列表、本体加 `when false` 补丁三者状态完全相同；
   - 三个可交换补丁（`add 1`、`scale 2`、`at_most 28`）的 6 种加载排列状态完全相同；
   - 多层补丁（`around` 两次 `next`、`before { yield }`、`after`、`map`、`replace`、`case`、`extend`）两次独立运行快照一致。
3. **语法解析模式**（`faux-properties parse`）：从标准输入读取源码并运行词法与语法分析，输出 `true` 或 `false`，用于检验解析器不崩溃。
4. **语法变异模式**（`faux-properties syntax <种子> [generated]`）：配合 `syntax_campaign.py` 对语料与随机生成的源码做语法级变异并检查解析器稳定性。

另有两个专项检查入口：

- `places`（`src/bin/places.rs`）：按种子构造数组整体赋回、Map 整体赋回、Map 删键重插以及实体组件摘除重装场景，检查旧位置访问报失效、编辑后新形成的位置可正常读写。
- `loader.py`（单元测试见 `test_loader.py`）：逐帧对照“仅本体”与“本体加空模组”的快照差异；若发现差异，按行缩小复现源码并归档到 `found/`。

`campaign.py` 在独立子进程中并行调度 `faux-properties` 的语料解析、活跃场景与批量种子，为每个用例设置超时上限，并自动扫描 `std/`、`conformance/` 下的全部 `.fox` 文件以及 `docs/src/` 中所有 `fx` 代码块送入 `parse` 模式。

## 运行方式

当前 `src/main.rs` 仍通过 `include_str!` 读取一份已移除的测试输入。恢复或替换这份输入后才能构建 `faux-properties`。

所有命令均在仓库根目录执行。建议指定独立的 `CARGO_TARGET_DIR`，避免覆盖 `compiler/target`。

构建并直接运行批量种子模式（例如跑 1,000 个种子；复现单个种子将数量设为 `1`）：

```sh
CARGO_TARGET_DIR=/tmp/faux-fuzz-target \
  cargo run --manifest-path fuzz/Cargo.toml --release --locked --offline -- 0 1000
```

单独运行一个活跃场景种子或位置失效测试：

```sh
CARGO_TARGET_DIR=/tmp/faux-fuzz-target \
  cargo run --manifest-path fuzz/Cargo.toml --release --locked --offline -- live 0

CARGO_TARGET_DIR=/tmp/faux-fuzz-target \
  cargo run --manifest-path fuzz/Cargo.toml --release --locked --offline --bin places -- 0 1000
```

使用隔离驱动批量运行语料解析、活跃场景、批量种子与语法变异：

```sh
CARGO_TARGET_DIR=/tmp/faux-fuzz-target \
  cargo build --manifest-path fuzz/Cargo.toml --release --locked --offline

python3 fuzz/campaign.py /tmp/faux-fuzz-target/release/faux-properties \
  --start 0 --count 100 --jobs 4 --timeout 10

python3 fuzz/syntax_campaign.py /tmp/faux-fuzz-target/release/faux-properties --count 256
```

## 已有运行记录

在一轮 300,000 个连续种子（`0` 至 `299999`）的批量种子运行中，未观察到编译器或解释器崩溃、逐帧快照分叉、回滚不完整或重试不一致：

- 通过编译并装载：225,180 个用例
- 按预期拒绝且诊断格式完整：74,820 个用例
- 两次独立编译装载后逐字节一致推进：831,653 帧
- 故障回滚及原样重试一致：17,479 个用例

## 当前局限

- 这套工具是有界模板性质测试，不是覆盖率引导的通用模糊测试器；输入结构受固定模板范围限制。
- 每个用例只在有限帧数内推进，零失败结果不能排除模板之外输入上的崩溃或死循环。
- 仅 `loader.py` 针对空模组快照差异实现了按行缩小与归档；`faux-properties` 自身尚未实现通用失败用例缩小。
- 故障校验只保证回滚与重试前后一致，没有独立语义预言机判定每条故障码本身是否符合语言规范。
