#!/bin/sh
set -eu
snapshot=$1; target=$2; case_dir=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d /tmp/faux-repro.XXXXXX)
cd "$work"
cp "$case_dir"/*.fx .
"$target"/fauxc host.fx --mod mod_1.fx
"$snapshot"/formal-front/.lake/build/bin/fauxfront check host.fx --mod mod_1.fx
