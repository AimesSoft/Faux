#!/bin/sh
set -eu
snapshot=$1; target=$2; case_dir=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d /tmp/faux-repro.XXXXXX)
cd "$work"
cp "$case_dir"/*.fox .
cp "$case_dir/script.json" .
"$target"/fauxc run "$snapshot"/std/core.fox "$snapshot"/std/shell.fox host.fox --frames 1 --dump
"$target"/fauxc emit "$snapshot"/std/core.fox "$snapshot"/std/shell.fox host.fox -o "$work"
"$target"/faux-pipeline "$work" "$work"/script.json std.core std.shell sample --mods
"$snapshot"/formal/.lake/build/bin/fauxcore "$work"/script.json sample.json std.core.json std.shell.json
