# 三种 C 宿主都用不嵌入兼容调度库的发布工具编制程序和变更。
faux_release() {
    cargo run --locked --offline --no-default-features --manifest-path pipeline/Cargo.toml -- release "$@"
}

faux_prepare() {
    printf '{"prepare":{"generation":0,"change":'
    cat "$1"
    printf '}}'
}
