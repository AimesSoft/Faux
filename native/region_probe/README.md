# 区域 C 替换钩子与计数/上界量具

本目录提供托管区域 C 的计数插桩与上界消融脚本，**只做量具，不改执行语义**。它可以在一份真实的托管区域 C 上统计每帧执行了多少次检查、计费、世界读写与宿主回调，并派生单类或全类关检查的上界探针，不必为每个变体重编 `native`。

## 组成

| 文件 | 作用 |
|---|---|
| `native/src/bin/program.rs` 的 `region_source` | 区域 C 替换钩子：环境变量 `N6_REGION_C` 指向一个 `.c` 文件时，`program` 用该文件替换本次生成的托管区域 C；`n3.h`、入口计划与 LLVM 镜像不动 |
| `variants.py` | 从生成的托管区域 C 派生 `count.c`（计数版）与 `upper_*.c`（上界消融版） |
| `script.py` / `expected/` | 确定性输入脚本与提交的计数期望文件；`check.py` 做端到端验收 |
| `measure.py` | 成对交替计时驱动，比较上界变体相对原文的每帧时间 |

## 用法

先以 release 模式构建 `fauxc` 与 `program`，再对仓库内公开样例运行验收：

```sh
python3 native/region_probe/script.py fields 300 /tmp/fields_300.json
python3 native/region_probe/check.py \
    --sources bench/faux/common.fox bench/faux/fields.fox \
    --script /tmp/fields_300.json \
    --modules bench kernel \
    --expected native/region_probe/expected/bench_fields_300.json
```

`check.py` 依次执行：跑一次 `bench-sealed` 获取生成的 `hosted.c` → 派生变体 → **每个变体单独过一遍 `clang -std=c11 -O2 -c`** → 计数版整条链路跑通并与参考驱动逐帧对照 → 将 `PROBE_COUNT` 各项与期望文件逐项精确比较。

单独以某个变体计时：

```sh
N6_REGION_C=<变体.c> program bench-sealed <制品> <脚本> <输出目录> <模块…>
```

## 计数版

`count.c` 在宏入口（计费、槽号检查、宿主回调）和函数体内的检查点前插入自增，动态库卸载或进程退出时打印 `PROBE_COUNT <分项> <次数>`。分项：

| 分项 | 统计对象 |
|---|---|
| `charge` | `N6_CHARGE` 计费宏实际执行次数 |
| `overflow` | `N6_OVERFLOW` 溢出检查执行次数 |
| `divide_zero` | `N6_DIVIDE_ZERO` 除零检查执行次数 |
| `out_of_bounds` | `N6_OUT_OF_BOUNDS` 数组越界检查执行次数 |
| `invalid_location` | `N3_INVALID_LOCATION` 位置有效性检查执行次数 |
| `invalid_check` | `N6_CHECK` 槽号检查宏实际执行次数 |
| `overlapping` | `N6_OVERLAPPING` 可写实参重叠门禁执行次数 |
| `world_read` / `world_write` | `n3_region_v2_read`/`read_sum` 与 `n3_region_v2_write` 调用次数 |
| `host_call` | `N6_HOST`/`N6_HOST_IN` 宿主回调实际执行次数 |

口径是「这条检查或调用被实际执行了几次」，不是「失败了几次」。

## 上界消融版

`upper_<类别>.c` 把一整类检查换成「求值但不返回」（保留条件里的计算与副作用，只去掉失败返回），`upper_all.c` 把所列各类一起关。这些变体**故意不合法**：只用来估算整类检查的代价上界，验收只要求经 `clang` 编译通过，不参与交付。

## 约束

- 变体只用于量具，不进入交付产物；`program` 只在设了 `N6_REGION_C` 时走替换。
- 识别规则只依赖生成器的稳定输出形态（宏名、`N6_*` 故障码、`n3_region_v2_*` 入口名），不依赖任何样例程序的函数名或路径。
- `expected/` 下为确定性计数，验收做逐项精确整数相等比较。
