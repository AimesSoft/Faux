#!/bin/sh
# 发布工具准备两次工程修订。接收端只有静态镜像、工程归档和无文本前端的宿主。
set -eu
tmp=$1
target=$2
mkdir "$tmp"
. runtime/host/tests/release.sh

project() {
    op=$1
    shift
    faux_release project "$op" "$tmp/store" "$@"
}
project build examples/evolving service.fx --mods rule.fx correction.fx > /dev/null
project export "$tmp/base" > "$tmp/base.id"
project checkout "$tmp/draft" > /dev/null
printf '\r\n// 只增加注释\r\n' >> "$tmp/draft/rule.fx"
project publish "$tmp/draft" > /dev/null
project export "$tmp/notes" > "$tmp/notes.id"
project export "$tmp/detached" --structured > /dev/null
project checkout "$tmp/later" > /dev/null
sed 's/value \* 2/value * 4/' "$tmp/later/rule.fx" > "$tmp/revised"
mv "$tmp/revised" "$tmp/later/rule.fx"
project publish "$tmp/later" > /dev/null
project export "$tmp/edited" > "$tmp/edited.id"

# export 给出紧凑的单行 JSON。保留基础的 P、S，把候选归档作为 JSON 字符串传入。
prepare() {
    printf '{"prepare_project":{"generation":%s,"current":"%s",' "$1" \
        "$(sed 's/\\/\\\\/g; s/"/\\"/g' "$tmp/$3")"
    sed 's/^{//' "$tmp/$2.id"
    printf '}'
}
field() {
    sed -n 's/.*"'"$1"'":"\([^"]*\)".*/\1/p' "$tmp/$2.id"
}
prepare 0 base notes > "$tmp/comment"
printf '{"version":"%s"}\n' "$(field version notes)" > "$tmp/bare.id"
prepare 0 bare notes > "$tmp/attach"
prepare 1 base edited > "$tmp/stale"
prepare 1 notes edited > "$tmp/change"
test -n "$(field version base)"
test "$(field version base)" = "$(field version notes)"
test "$(field version base)" != "$(field version edited)"
test "$(field projectRevision base)" != "$(field projectRevision notes)"

"$target/examples/link" "$tmp/base" "$tmp" --static-only
"${CC:-clang}" -O3 -Wno-override-module -c "$tmp/program.ll" -o "$tmp/program.o"
"${CC:-clang}" -O3 -c "$tmp/hosted.c" -o "$tmp/hosted.o"
"${CC:-clang}" -std=c11 -Wall -Wextra -Werror -DFAUX_NATIVE -I "$tmp" \
    runtime/host/tests/project.c "$tmp/symbols.c" "$tmp/program.o" "$tmp/hosted.o" \
    "$target/libfaux_host.a" -lpthread -ldl -lm -o "$tmp/app"
mkdir "$tmp/away"
mv "$tmp/store" "$tmp/draft" "$tmp/later" "$tmp/away/"
PATH=/missing "$tmp/app" "$tmp/base" "$tmp/catalog.json" "$tmp/detached" "$tmp/comment" "$tmp/stale" "$tmp/change" \
    "$(field projectRevision base)" "$(field projectRevision notes)" "$(field projectRevision edited)" "$tmp/attach"
