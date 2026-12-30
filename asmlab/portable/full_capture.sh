#!/bin/sh
set -eu
lab=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
fixtures=$(CDPATH= cd -- "${1:?需要包含 tide/ 和 voxel/ 的制品目录}" && pwd)
root=$(mktemp -d /tmp/c34-capture.XXXXXX)
target=${CARGO_TARGET_DIR:-/tmp/c34-capture-target}
revision=825c109fd4c56cfec15dede3b3f7057c006f6c04
mkdir "$root/frozen" "$root/tide" "$root/voxel"
git archive "$revision" compiler exec native pipeline runtime vm | tar -xf - -C "$root/frozen"
python3 "$lab/full_capture.py" "$root/frozen"
CARGO_TARGET_DIR="$target" cargo build --manifest-path "$root/frozen/pipeline/Cargo.toml" --offline --release -j4 --bin faux-pipeline
CARGO_TARGET_DIR="$target" cargo build --manifest-path "$root/frozen/exec/Cargo.toml" --offline --release -j4 --bin c34_replay
for game in tide voxel; do
    jq -c --arg game "$game" 'select(.workload == $game) | [.top[][0]]' "$lab/../raw/c34-hot.jsonl" > "$root/$game/regions.json"
    case "$game" in
        tide) set -- std.core std.shell std.tide tidegarden.data tidegarden.model tidegarden.currents tidegarden.production tidegarden.rays tidegarden.setup tidegarden.weather tidegarden.commands tidegarden.render --mods symbiosis deepcurrent flowmap buggy;;
        voxel) set -- std.core std.shell wgpu.input mc.world;;
    esac
    C34_CAPTURE="$root/$game" C34_PROGRAM="$root/$game/program.exec" "$target/release/faux-pipeline" "$fixtures/$game" "$fixtures/$game/script.json" "$@" > "$root/$game/out.jsonl"
    C34_EDGE_REGION=tidegarden.model::distance "$target/release/c34_replay" "$root/$game/program.exec" "$root/$game" "$root/$game/distance-edges.json" > "$root/$game/replay.jsonl"
done
printf '%s\n' "$root"
