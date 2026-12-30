#!/bin/sh
set -eu
snapshot=$1; target=$2; case_dir=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d /tmp/faux-repro.XXXXXX)
cd "$work"
cp "$case_dir"/*.fox .
"$target"/fauxc host.fox --mod mod_1.fox
"$snapshot"/formal-front/.lake/build/bin/fauxfront check host.fox --mod mod_1.fox
