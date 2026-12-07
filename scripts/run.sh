#!/usr/bin/env bash
set -euo pipefail

cargo build --release -p rever

scratch="${REVER_SCRATCH:-$PWD/var/xdg}"
mkdir -p "$scratch"/{config,state,data,cache}

exec env XDG_CONFIG_HOME="$scratch/config" XDG_STATE_HOME="$scratch/state" \
    XDG_DATA_HOME="$scratch/data" XDG_CACHE_HOME="$scratch/cache" \
    target/release/rever "$@"
