#!/bin/sh
set -eu
root=$1; target=$2; here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d /tmp/faux-anchor.XXXXXX)
cd "$here"
"$target/fauxc" run host.fox --mod mod.fox --frames 3 --dump
"$target/fauxc" emit host.fox --mod mod.fox -o "$work"
"$target/faux-pipeline" "$work" script.json t --mods m
"$root/formal/.lake/build/bin/fauxcore" script.json "$work/t.json" "$work/m.json"
