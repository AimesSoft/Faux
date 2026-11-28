# 快速解释器（`vm/`）

本目录实现面向无 JIT 设备的快速字节码解释器（`faux-vm`），将执行形编译、校验为紧凑字节码并执行，提供安全模式（`safe`）与快速模式（`fast`）两种路径。

## 与其他目录的关系

- 输入消费 `exec/` 的执行形，运行期世界状态与位置操作委托给 `runtime/`。
- `loads/` 中的十项微基准负载与 `bench/` 同源。
- `asmlab/` 针对本解释器的热区单独验证 arm64 汇编实现，目前尚未并入本目录。

## 构建与运行

在本目录运行契约、差分与模拟测试：

```sh
cargo test
```

编译、校验或运行单份执行形：

```sh
cargo run --release -- trace loads/math.exec fast
cargo run --release -- compile loads/math.exec /tmp/math.bc
cargo run --release -- verify loads/math.exec /tmp/math.bc
```

在本目录与关闭 JIT 的 LuaJIT 跑十项微基准对照（依赖本机 `luajit` 与 `bench/results.json`）：

```sh
python3 measure.py
```

## 当前状态

十项微基准中已有多数快于关闭 JIT 的 LuaJIT，查询、映射表、任务三项仍慢。完整游戏上的整帧耗时尚未优化，目前慢于参考解释器，正在改 `runtime/` 的热路径。详细进度见 [docs/src/status.md](../docs/src/status.md)。
