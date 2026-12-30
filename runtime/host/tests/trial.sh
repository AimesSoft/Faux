#!/bin/sh
set -eu
printf '{"trial":{"generation":0,"replay":[{"entry":"service::bonus","args":[11],"result":{"Ok":12}}],"change":'
cat "$1"
printf '}}'
