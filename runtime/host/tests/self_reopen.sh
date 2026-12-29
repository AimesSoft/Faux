#!/bin/sh
# 编制变更时有解析器，运行时只携带可编辑的结构图和静态地址表。
set -eu
tmp=$1
target=$2
mkdir -p "$tmp"
pipeline() {
    cargo run --locked --offline --manifest-path pipeline/Cargo.toml -- release "$@"
}
pipeline pack "$tmp/base" examples/evolving/self_edit.fx
cat > "$tmp/edits" <<'JSON'
[{"add":"module growth : sim\nfn scale(x:i32)->i32 { 2*x }\npatch wrap on notebook.score { around(n) { scale(next(n)) } }"}]
JSON
pipeline change "$tmp/base" "$tmp/ready" "$tmp/edits"

# Faux 接收 JSON 文本。构建工具输出紧凑的单行 JSON，转义后作为 Text 参数。
invoke_text() {
    arg=$(printf '%s' "$2" | sed 's/\\/\\\\/g; s/"/\\"/g')
    printf '{"invoke":{"entry":"notebook::%s","args":["%s"]}}' "$1" "$arg"
}
invoke_text apply "$(cat "$tmp/ready")" > "$tmp/growth"
printf '%s' '{"invoke":{"entry":"notebook::adjust_use","args":["bonus::tip","growth::scale","/uses/0",3]}}' > "$tmp/adjust"
invoke_text compose '[{"patch":"third::more","target":"bonus::tip","key":"$entry","op":"add","value":5}]' > "$tmp/third"
invoke_text compose '[{"remove":"growth"},{"remove":"bonus"},{"remove":"third"}]' > "$tmp/undo"

"$target/examples/link" "$tmp/base" "$tmp" --static-only
"${CC:-clang}" -O3 -Wno-override-module -c "$tmp/program.ll" -o "$tmp/program.o"
"${CC:-clang}" -O3 -c "$tmp/hosted.c" -o "$tmp/hosted.o"
"${CC:-clang}" -std=c11 -Wall -Wextra -Werror -DFAUX_NATIVE -I "$tmp" \
    runtime/host/tests/self_reopen.c "$tmp/symbols.c" "$tmp/program.o" "$tmp/hosted.o" \
    "$target/libfaux_host.a" -lpthread -ldl -lm -o "$tmp/app"
PATH=/missing "$tmp/app" "$tmp/base" "$tmp/catalog.json" "$tmp/growth" "$tmp/adjust" "$tmp/third" "$tmp/undo"
