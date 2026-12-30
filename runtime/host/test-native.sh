#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
. runtime/host/tests/release.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo build --locked --offline --manifest-path runtime/host/Cargo.toml --no-default-features --features native --lib --example link
faux_release pack "$tmp/program.json" runtime/host/tests/service.fox runtime/host/tests/storage.fox
faux_release change "$tmp/program.json" "$tmp/change.json" runtime/host/tests/change.json
faux_release derive "$tmp/program.json" "$tmp/next.json" "$tmp/change.json"
printf '[{"remove":"adjust"}]' > "$tmp/remove"
faux_release change "$tmp/next.json" "$tmp/back.json" "$tmp/remove"
{
    printf '{"migrate":{"generation":1,"change":'
    cat "$tmp/back.json"
    printf ',"migration":[]}}'
} > "$tmp/rollback"
{
    printf '{"adopt":'
    cat "$tmp/back.json"
    printf '}'
} > "$tmp/undo"
printf '{"adopt":' > "$tmp/command"
cat "$tmp/change.json" >> "$tmp/command"
printf '}' >> "$tmp/command"
for converter in fail scale; do
    {
        printf '{"migrate":{"generation":0,"change":'
        cat "$tmp/change.json"
        printf ',"migration":[{"convert":["service::total","service::total","adjust::%s"]}]}}' "$converter"
    } > "$tmp/$converter"
done
target=${CARGO_TARGET_DIR:-runtime/host/target}/debug
if [ "${1:-}" = static ]; then
    FAUX_CLANG="$tmp/no-clang" "$target/examples/link" "$tmp/program.json" "$tmp" --static-only
    test ! -e "$tmp/application"
    test ! -e "$tmp/cache"
else
    "$target/examples/link" "$tmp/program.json" "$tmp"
fi
# 在同一翻译单元检查静态地址表的声明与生成的区域定义。
"${CC:-clang}" -std=c11 -I runtime/include -fsyntax-only -include "$tmp/hosted.c" "$tmp/symbols.c"
"${CC:-clang}" -O3 -Wno-override-module -c "$tmp/program.ll" -o "$tmp/program.o"
"${CC:-clang}" -O3 -c "$tmp/hosted.c" -o "$tmp/hosted.o"
# 同样的入口名和布局，只有函数里的常量不同。替换任一对象都要在链接时发现。
mkdir "$tmp/other"
sed 's|12/n|13/n|' runtime/host/tests/service.fox > "$tmp/other/service.fox"
faux_release pack "$tmp/other/program.json" "$tmp/other/service.fox" runtime/host/tests/storage.fox
"$target/examples/link" "$tmp/other/program.json" "$tmp/other" --static-only
printf 'int main(void) {return 0;}\n' > "$tmp/main.c"
for object in program hosted; do
    if [ "$object" = program ]; then
        other="$tmp/other/program.ll" kept="$tmp/hosted.o"
    else
        other="$tmp/other/hosted.c" kept="$tmp/program.o"
    fi
    if "${CC:-clang}" -Wno-override-module "$tmp/main.c" "$tmp/symbols.c" "$other" "$kept" \
        -lm -o "$tmp/mixed" 2>"$tmp/link.err"; then
        echo "混配 $object 对象仍能链接" >&2
        exit 1
    fi
    grep -Eq "faux_linked_.*_${object}" "$tmp/link.err"
done
# 交叉验证只使用 Clang 的目标后端与内建头文件，不读取构建机的 libc 头文件。
for triple in ${FAUX_CROSS_TARGETS:-}; do
    for source in program.ll hosted.c symbols.c; do
        "${CC:-clang}" -target "$triple" -ffreestanding -nostdlibinc -O3 \
            -Wno-override-module -c "$tmp/$source" -o "$tmp/cross.o"
        test -s "$tmp/cross.o"
    done
    echo "$triple program.ll hosted.c symbols.c passed"
done
linked_only=
if [ "${1:-}" = static ]; then
    # 构建机先生成原生对象，受限目标只接收已链接的符号。
    static_target=${CARGO_TARGET_DIR:-runtime/host/target}/static
    FAUX_STATIC_RUNTIME=1 FAUX_STRUCTURED_ONLY=1 CARGO_TARGET_DIR="$static_target" cargo build --locked --offline \
        --manifest-path runtime/host/Cargo.toml --no-default-features --features native --lib --example link
    target=$static_target/debug
    linked_only=-DFAUX_LINKED_ONLY
    # 只带结构化前端的工具可从同一发布物重建交叉编译输入，不能在设备上编译动态库。
    "$target/examples/link" "$tmp/program.json" "$tmp/again" --static-only
    for file in catalog.json program.ll hosted.c symbols.c n3.h faux_host.h; do
        cmp "$tmp/$file" "$tmp/again/$file"
    done
    if FAUX_CLANG="$tmp/no-clang" "$target/examples/link" "$tmp/program.json" "$tmp/dynamic" 2>"$tmp/error"; then
        echo "静态工具意外生成动态库" >&2
        exit 1
    fi
    grep -q '不在设备上编译或缓存原生镜像' "$tmp/error"
    test ! -e "$tmp/dynamic/cache"
    if grep -a -q 'LLVMOrcCreateLLJIT' "$target/libfaux_host.a"; then
        echo "静态宿主仍包含 LLVM ORC 装载器" >&2
        exit 1
    fi
    if nm -C "$target/libfaux_host.a" 2>"$tmp/symbol-errors" | grep -Eq 'faux::(lexer::Lexer|parser::Parser)'; then
        echo "结构化运行器仍包含源码解析器" >&2
        exit 1
    fi
    if grep -aEq 'module std\.(game|shell|core)[[:space:]]' "$target/libfaux_host.a"; then
        echo "结构化运行器仍包含内嵌源码" >&2
        exit 1
    fi
    nm -Au "$target/libfaux_host.a" >"$tmp/imports" 2>"$tmp/nm-errors"
    grep -q ':faux_native-' "$tmp/imports"
    if grep -E ':faux_native-.*[[:space:]]_?(dlopen|dlclose|dlsym)$' "$tmp/imports"; then
        echo "静态原生库仍引用动态加载函数" >&2
        exit 1
    fi
fi
"${CC:-clang}" -std=c11 -Wall -Wextra -Werror -DFAUX_NATIVE $linked_only -I runtime/include \
    runtime/host/tests/abi.c "$tmp/symbols.c" "$tmp/program.o" "$tmp/hosted.o" \
    "$target/libfaux_host.a" -lpthread -ldl -lm -o "$tmp/abi"
faux_prepare "$tmp/change.json" > "$tmp/prepare"
sh runtime/host/tests/trial.sh "$tmp/change.json" > "$tmp/trial"
"$tmp/abi" "$tmp/program.json" "$tmp/catalog.json" "$tmp/application" "$tmp/command" "$tmp/fail" "$tmp/scale" "$tmp/rollback" "$tmp/undo" \
    "$tmp/other/program.json" "$tmp/other/catalog.json" "$tmp/prepare" "$tmp/trial"
if [ "${1:-}" = static ]; then
    sh runtime/host/tests/self_reopen.sh "$tmp/notebook" "$target"
    sh runtime/host/tests/project.sh "$tmp/project" "$target"
fi
