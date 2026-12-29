# 用记录试验读数换算

[meter.fx](meter.fx) 累计实际读数。新规则把每次收到的数乘二。先让分支用两条历史读数试算，线上继续按旧规则记账。

在仓库根目录执行。每条命令独占一行，记录里的 `Ok` 表示外部调用成功交付这个值，`Err` 携带宿主故障文本。对于返回和类型的 Faux 函数，还需要把实际的业务值放进 `Ok`。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
live="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
"$live" --cache "$work/cache" build "$work/base" examples/evolving/meter.fx
cat >"$work/steps.jsonl" <<'JSON'
{"op":"call","entry":"readings::record","args":[5]}
{"op":"prepare","change":[{"revise":"readings::adjust","body":"{ n*2 }"}]}
{"op":"trial","name":"double","replay":[{"entry":"readings::measure","args":[2],"result":{"Ok":10}},{"entry":"readings::measure","args":[2],"result":{"Ok":11}}]}
{"op":"trialCall","name":"double","entry":"readings::sample","args":[2]}
{"op":"trialCall","name":"double","entry":"readings::delayed","args":[2]}
{"op":"trialDrain","name":"double"}
{"op":"trialSnapshot","name":"double"}
{"op":"snapshot"}
{"op":"call","entry":"readings::record","args":[3]}
{"op":"promote","name":"double"}
{"op":"call","entry":"readings::record","args":[4]}
JSON
for mode in interpreter jit; do
    "$live" --profile "$mode" run "$work/base" "$work/steps.jsonl"
done
```

初值 5。分支第一次调用得到 25，第二次先挂起。排空一步后，分支和线上快照分别为 47 和 5。线上再次提交后变成 8。`promote` 复核最初准备的变更，并在最新线上状态上执行迁移。最后一次得到 16。

每个分支独立消耗自己的记录。外调的顺序、入口、实参和结果布局必须匹配，缺失或不符时报告 `Unavailable`。该分支不能再试算或采用。分支命令的顶层版本属于线上实例，`trial` 中另有分支版本、代次、打印输出与剩余记录数 `remaining`。可同时运行多条命名分支。线上代次改变或分支自行采用了新的变更，原试验的 `promote` 返回 `Stale`。

`{"op":"trialRoots","name":"double"}` 可在分支中枚举根和组件的布局名，不取得闭包引用。`trialSnapshot` 复制值，列出分支内的阻塞者和宿主持有的闭包编号。用 `{"op":"trialRelease","name":"double","id":1}` 释放对应编号。成功采用时移除分支。其余情况可用 `{"op":"discardTrial","name":"double"}` 单独结束试验。
