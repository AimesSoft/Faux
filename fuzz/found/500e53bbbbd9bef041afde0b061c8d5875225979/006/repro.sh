#!/bin/sh
set -eu
root=$1; target=$2; here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d /tmp/faux-fixed.XXXXXX)
FAUX_CHECK_TYPED_VM=1 "$target/faux-differential" "$work" replay "$here/host.fox"
"$root/formal/.lake/build/bin/fauxcore" "$here/script.json" "$work/sample.json"
