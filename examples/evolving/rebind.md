# 把消息规则的一次调用拆成两次

[规则](rule.fox)把 `two` 解析成 `weight(1)`，值为 2。[修正](correction.fox)给这一次调用加 3，得到 5。[草案](rebind.fox)保留原有分支，增加 `four`，把它解析成 `weight(2)`。原来唯一的 `weight` 调用现在有两处。需要决定哪一条消息继续享有修正。

`editor::draft` 的静态条件为假，只提供草案。服务通过 `std.program` 取出草案的结构化体，在 `rule::double` 的环境中校验，返回冲突和候选。以下命令在 Linux 的同一个 Bash 会话中执行。构建使用仓库根目录。之后进入临时目录，删除刚生成的编译缓存，运行器的 `PATH` 指向空路径。Python 3 只负责读写宿主协议。

```sh
cargo build --locked --offline --manifest-path native/Cargo.toml --bin faux-live
repo=$(pwd)
work=$(mktemp -d)
tool="${CARGO_TARGET_DIR:-native/target}/debug/faux-live"
src=examples/evolving
"$tool" --cache "$work/code" build "$work/app" "$src/service.fox" \
    --mods "$src/rule.fox" "$src/correction.fox" "$src/rebind.fox" > "$work/build"
cp "$tool" "$work/tool"
cd "$work"
rm -r code
printf '%s\n' '{"op":"call","entry":"editor::review"}' |
    env -i PATH=/absent ./tool run app > review
python3 - <<'PY'
import json
with open("review") as f:
    data = json.loads(json.load(f)["result"])
choices = data["selectors"][0]["candidates"]
for i, item in enumerate(choices):
    print(i, item["key"], item["valid"], item["targets"])
PY
```

两个候选键分别为 `two` 和 `four`，单独指定任一处后整批变更能通过检查。以下选择第二处，再在同一实例上重用旧报告试一次。

```sh
python3 - <<'PY' > actions
import json
with open("review") as f:
    data = json.loads(json.load(f)["result"])
def call(name, *args):
    print(json.dumps(dict(op="call", entry=name, args=args)))
choice = [data["version"], "/selectors/0/candidates/1"]
call("editor::choose", *choice)
call("editor::status")
call("service::decode", "two")
call("service::decode", "four")
call("editor::choose", *choice)
PY
for profile in interpreter jit; do
    env -i PATH=/absent ./tool --profile "$profile" run app actions > "$profile"
    python3 - "$profile" <<'PY'
import json,sys
with open(sys.argv[1]) as f:
    print([json.loads(s)["result"] for s in f])
PY
done
cd "$repo"
```

两种配置的输出都是 `Pending`、`Adopted`、2、7、`Stale`。把 `/candidates/1` 改成 `/candidates/0` 并在初版上重新运行，两个值分别是 5 和 4。[回归测试](../../native/tests/rebinding.rs)把两次选择分别和参考执行、全量原生比较，还检查了未知位置不换版。
