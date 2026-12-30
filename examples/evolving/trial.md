# 用记录试验读数换算

[meter.fox](meter.fox) 累计实际读数。新规则把每次收到的数乘二。先让分支用两条历史读数试算，线上继续按旧规则记账。

在仓库根目录执行。每条命令独占一行，记录里的 `Ok` 表示外部调用成功交付这个值，`Err` 携带宿主故障文本。对于返回和类型的 Faux 函数，还需要把实际的业务值放进 `Ok`。

```sh
work=$(mktemp -d)
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
live="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
"$live" --cache "$work/cache" build "$work/base" examples/evolving/meter.fox
cat >"$work/steps.jsonl" <<'JSON'
{"op":"call","entry":"readings::record","args":[5]}
{"op":"prepare","change":[{"revise":"readings::adjust","body":"{ n*2 }"}]}
{"op":"trial","name":"double","replay":[{"entry":"readings::measure","args":[2],"result":{"Ok":10}},{"entry":"readings::measure","args":[2],"result":{"Ok":11}}]}
{"op":"trialReport","name":"double"}
{"op":"trialInspect","name":"double","id":"readings::adjust"}
{"op":"trialFrames","name":"double","region":"readings::adjust"}
{"op":"trialCall","name":"double","entry":"readings::sample","args":[2],"sample":true}
{"op":"trialCall","name":"double","entry":"readings::delayed","args":[2]}
{"op":"trialDrain","name":"double","sample":true}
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

重放不能复制闭包或 `unique struct`。即使它们藏在数组里或作为表键，外调也会报告 `Unavailable` 并保留这条记录。空容器和普通 `own` 参数仍可重放。若签发唯一资源的外调只记录了宿主故障 `Err`，分支会消费这条故障记录，不会创建资源。

`{"op":"trialRoots","name":"double"}` 可在分支中枚举根和组件的布局名，不取得闭包引用。`trialSnapshot` 复制值，列出分支内的阻塞者和宿主持有的闭包编号。用 `{"op":"trialRelease","name":"double","id":1}` 释放对应编号。成功采用时移除分支。其余情况可用 `{"op":"discardTrial","name":"double"}` 单独结束试验。

`trialReport`、`trialInspect` 和 `trialFrames` 分别查询分支当前的执行计划、定义和选版帧。即使分支自行修改了程序，也可继续查看它的新版本。查询不会消费重放记录。

给 `trialCall` 或 `trialDrain` 加上 `"sample":true` 可以[按工作采样](self_edit.md#按一次工作采样)。`sample` 中的版本、执行身份、代次和 `sample.trial.remaining` 取自该分支接单时，外层的 `trial` 列出结算后的值。本例两次采样前的剩余记录数依次为 2 和 1，工作结束后分别为 1 和 0。

如果同一个泛型外调有多个具体签名，向 `trialInspect` 传入外调声明名可查到 `externalLayouts`。重放时在每条记录的 `layout` 中提供对应的参数与结果布局。即使 JSON 实参相等，也要区分 `i32` 和 `i64`。格式和 [C 宿主](../../runtime/host/README.md#分支试验) 一致。

跨版本重放时请保存原始 `requestLayouts` 中的完整布局。具名记录、枚举和登记编号的布局包含 `schema`，用于核对声明来源和嵌套布局。例如两个版本的枚举都有编号 0，交换分支后重放旧记录会得到 `Unavailable`，剩余条数不变。只改无关函数体仍可使用旧记录。省略 `schema` 的旧输入按当前布局模拟，无法核对发送版本的类型来源。
