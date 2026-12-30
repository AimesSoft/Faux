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
mkdir "$tmp/input"
for file in service rule correction; do
    cp "examples/evolving/$file.fox" "$tmp/input/"
done
# 故障前写入同一持久根，下一次接收消息时也会检查这一段已经回滚。
printf '\nfn broken(n:i32)->i32 { connection.total += 100; 14/n }\n' >> "$tmp/input/service.fox"
printf 'fn reject(old:Connection)->Connection { Connection {accepted:old.accepted,total:1/(old.total-5)} }\n' >> "$tmp/input/service.fox"
project build "$tmp/input" service.fox --mods rule.fox correction.fox > /dev/null
project export "$tmp/base" > "$tmp/base.id"
project checkout "$tmp/draft" > /dev/null
{
    printf '// 只增加注释\r\n'
    cat "$tmp/input/service.fox"
} > "$tmp/draft/service.fox"
project publish "$tmp/draft" > /dev/null
project export "$tmp/notes" > "$tmp/notes.id"
project export "$tmp/detached" --structured > /dev/null
project checkout "$tmp/later" > /dev/null
sed 's/value \* 2/value * 4/' "$tmp/later/rule.fox" > "$tmp/revised"
mv "$tmp/revised" "$tmp/later/rule.fox"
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
select_release() {
    printf '{"prepare_release":{"generation":%s,"targetVersion":"%s","targetProjectRevision":"%s","current":"%s","migration":%s,' \
        "$1" "$(field version "$3")" "$(field projectRevision "$3")" \
        "$(sed 's/\\/\\\\/g; s/"/\\"/g' "$tmp/$3")" "$4"
    sed 's/^{//' "$tmp/$2.id"
    printf '}'
}
prepare 0 base edited > "$tmp/skipped"
select_release 0 base edited '[{"convert":["service::connection","service::connection","service::reject"]}]' > "$tmp/failed"
select_release 0 base edited '[]' > "$tmp/jump"
select_release 1 edited base '[]' > "$tmp/back"
# 故障所在行只有 ASCII。用原文字节单独计算行、列和起始字节。
location() {
    LC_ALL=C awk 'index($0, "14/n") {col = index($0, "14/n"); print NR ":" col ":" bytes + col - 1; exit}
                  {bytes += length($0) + 1}' "$tmp/$1/service.fox"
}
original=$(location input)
annotated=$(location draft)
test "$original" != "$annotated"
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
mv "$tmp/input" "$tmp/store" "$tmp/draft" "$tmp/later" "$tmp/away/"
PATH=/missing "$tmp/app" "$tmp/base" "$tmp/catalog.json" "$tmp/detached" "$tmp/comment" "$tmp/stale" "$tmp/change" \
    "$(field projectRevision base)" "$(field projectRevision notes)" "$(field projectRevision edited)" "$tmp/attach" \
    "$(field version base)" "$(field version edited)" "$original" "$annotated" \
    "$tmp/skipped" "$tmp/failed" "$tmp/jump" "$tmp/back"
