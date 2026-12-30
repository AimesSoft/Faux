# 可选注册项和自定义声明

[registry.fox](registry.fox) 用普通结构体、注册表和 `form` 定义 `rule`。[choices.fox](choices.fox) 使用它定义 `repeat`，并在 `dispatch` 中优先查询可选的 `bonus`。[bonus.fox](bonus.fox) 由另一位作者添加这个条目。

在仓库根目录执行。先复制源文件到临时目录供打包，打包后删除副本。修订只读上一个发布物和编辑数组。

```sh
cargo build --locked --offline --manifest-path pipeline/Cargo.toml --no-default-features --bin faux-pipeline
tool="${CARGO_TARGET_DIR:-pipeline/target}/debug/faux-pipeline"
out=$(mktemp -d)
cp examples/evolving/rules/registry.fox examples/evolving/rules/choices.fox examples/evolving/rules/bonus.fox "$out/"
"$tool" release pack "$out/base" "$out/registry.fox" --mods "$out/choices.fox"
rm "$out/registry.fox" "$out/choices.fox"
"$tool" release reference "$out/base" actions::dispatch '[3]'
"$tool" release inspect "$out/base" actions::present
"$tool" release append "$out/base" "$out/added" "$out/bonus.fox"
rm "$out/bonus.fox"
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

## 把可选模块保存为普通数据

[controller.fox](controller.fox) 的 `disable` 先向运行中的版本查询 `more::*`，取出 `moduleEdits` 数组存入文本状态，再申请撤下 `more`。下面先把 `bonus` 改成乘三。离线重发时不带这个模块，重启后由 `enable` 从检查点里的数组构造变更。

在仓库根目录用 Bash 执行。构建与重新编译需要本机原生工具。最后一步使用已交付的运行器、重新编译的应用和检查点。

```sh
cargo build --locked --offline --manifest-path native/Cargo.toml --no-default-features --bin faux-live
work=$(mktemp -d)
cp "${CARGO_TARGET_DIR:-native/target}/debug/faux-live" examples/evolving/rules/*.fox "$work/"
(
    cd "$work"
    ./faux-live --cache code build initial registry.fox choices.fox controller.fox --mods bonus.fox
    rm registry.fox choices.fox controller.fox bonus.fox
    ./faux-live --cache code --profile interpreter run initial <<'JSON'
{"op":"prepare","change":[{"revise":"more::bonus","body":"{ n * 3 }"}]}
{"op":"adopt"}
{"op":"call","entry":"controller::disable","args":[3]}
{"op":"call","entry":"controller::status"}
{"op":"call","entry":"actions::dispatch","args":[3]}
{"op":"checkpoint","path":"state"}
{"op":"republish","dir":"without"}
JSON
    mkdir device
    mv without state faux-live device/
    cd device
    for profile in interpreter jit; do
        env -i PATH=/absent ./faux-live --profile "$profile" resume without state <<'JSON'
{"op":"call","entry":"controller::enable","args":[3]}
{"op":"call","entry":"controller::status"}
{"op":"call","entry":"actions::dispatch","args":[3]}
JSON
    done
)
```

撤下时三个调用依次返回 9、`Adopted`、6。重启后每种策略都返回 6、`Adopted`、9。申请变更的调用仍然使用先前规则。

查询空名称列出 `packages`。选择一个包时，`bindings` 给出它在当前版本中引用的包及来源，`moduleEdits` 提供按当前语法重新引入的编辑数组。有引入记录时，`introducedEdits` 给出初次语法。复制到其他程序会重新解析、检查所有引用并按新引入计算身份。要保留原有身份、修订和组合顺序，请使用完整发布物。
