#!/bin/sh
set -eu
if [ "$#" != 5 ]; then echo '用法：运行器 输出目录 起始种子 分片数 每片程序数' >&2; exit 1; fi
binary=$1; output=$2; start=$3; workers=$4; size=$5
mkdir -p "$output"
children=''; index=0
while [ "$index" -lt "$workers" ]; do
    end=$((start+size))
    "$binary" "$output/$start" "$start" "$end" >"$output/$start.jsonl" 2>"$output/$start.err" &
    children="$children $!"; start=$end; index=$((index+1))
done
status=0
for child in $children; do wait "$child" || status=1; done
exit "$status"
