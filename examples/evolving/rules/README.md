# 可选注册项和自定义声明

[registry.fx](registry.fx) 用普通结构体、注册表和 `form` 定义 `rule`。[choices.fx](choices.fx) 使用它定义 `repeat`，并在 `dispatch` 中优先查询可选的 `bonus`。[bonus.fx](bonus.fx) 由另一位作者添加这个条目。

在仓库根目录执行。先复制源文件到临时目录供打包，打包后删除副本。修订只读上一个发布物和编辑数组。

```sh
cargo build --locked --offline --manifest-path pipeline/Cargo.toml --no-default-features --bin faux-pipeline
tool="${CARGO_TARGET_DIR:-pipeline/target}/debug/faux-pipeline"
out=$(mktemp -d)
cp examples/evolving/rules/*.fx "$out/"
"$tool" release pack "$out/base" "$out/registry.fx" --mods "$out/choices.fx"
rm "$out/registry.fx" "$out/choices.fx"
"$tool" release reference "$out/base" actions::dispatch '[3]'
"$tool" release inspect "$out/base" actions::present
"$tool" release append "$out/base" "$out/added" "$out/bonus.fx"
rm "$out/bonus.fx"
"$tool" release reference "$out/added" actions::dispatch '[3]'
"$tool" release inspect "$out/added" more::bonus
"$tool" release inspect "$out/added" rules::Rules
printf '%s\n' '[{"revise":"more::bonus","body":"{ n * 3 }"}]' > "$out/edits"
"$tool" release edit "$out/added" "$out/revised" "$out/edits"
"$tool" release reference "$out/revised" actions::dispatch '[3]'
"$tool" release remove "$out/revised" "$out/removed" more
"$tool" release reference "$out/removed" actions::dispatch '[3]'
```

四次调用依次返回 6、13、9、6。`actions::present` 的 `registryChecks` 给出注册表、名称、使用位置和条目是否存在。查询 `rules::Rules` 可反查这些位置。对一个可选查询位置安装的子句，在条目出现和撤销时仍然指向相同条目。若该位置改为查询另一个名字，需要明确对应。

`more::bonus` 的 `declarationForm` 是 `rule`。其函数体使用与普通函数相同的 `introducedBody` 和 `editableBody` 接口，修订后仍由原声明形式登记。

`rules::Rules` 的 `registrations` 给出条目的登记位置和引入来源。动态名称无法确定时会标为 `unknown`。变更影响沿登记到达注册表的使用者，间接调用仍报告未知范围。
