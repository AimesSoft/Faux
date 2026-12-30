# 给已有对象逐个换算读数

[初版模块](sensor.fox) 用 `std.game` 提供的实体和组件来存储传感器数据。每个传感器挂有读数、标记和一个带捕获的回调。[修订版](sensor_update.fox) 用百分之一作为新单位，给标记增加权重，移除回调类型。

在仓库根目录运行。命令使用 Bash、Python 3 和本机 LLVM。按 `--mods` 引入的模块可以整体撤下。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
tool="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
printf 'module lab : sim\nuse std.game.*\n' > "$work/lab.fox"
"$tool" --cache "$work/cache" build "$work/base" "$work/lab.fox" --mods examples/evolving/sensor.fox
python3 - <<'PY' > "$work/operations.jsonl"
import json
from pathlib import Path

source = Path("examples/evolving/sensor_update.fox").read_text()
change = [{"remove": "sensor"}, {"add": source}]
migration = [
    {"convert": ["sensor::Reading", "sensor::Reading", "sensor::scale"]},
    {"relocate": ["sensor::Marker", "sensor::Label"]},
    {"discard": "sensor::Tag"}
]
for n in [2, 5]:
    print(json.dumps({"op": "call", "entry": "sensor::create", "args": [n]}))
print(json.dumps({"op": "prepare", "change": change, "migration": migration}))
for action in ["preview", "adopt"]:
    print(json.dumps({"op": action}))
print(json.dumps({"op": "call", "entry": "sensor::advance"}))
print(json.dumps({"op": "snapshot"}))
PY
for mode in interpreter jit; do
    "$tool" --cache "$work/cache" --profile "$mode" run "$work/base" "$work/operations.jsonl"
done
```

预演中两个对象各自保留原有出生号。读数从 2 和 5 换算成 200 和 500，标记保留原值 3 和 6 并获得默认权重 9。旧回调随 `Tag` 一起丢弃。第 1 代的 `advance` 执行后，读数为 201 和 501，标记为 12 和 15。

将 `sensor::scale` 换成 `sensor::fail`，第二个对象的转换会除零。预演和采用都返回 `Failed`，指出对象和声明。代次仍是 0，旧实例继续使用原始读数、标记和回调。由于新入口尚未发布，下一行调用 `sensor::advance` 也会失败，最后一行仍可检查旧状态。下面的测试在参考实例和两种增量配置中检查失败原子性、同名异源、歧义映射、句柄失效、检查点恢复与卸载。

```sh
cargo test --locked --offline --manifest-path native/Cargo.toml --features faux-vm/count --test component_migration
```
