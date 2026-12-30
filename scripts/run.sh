#!/usr/bin/env bash
set -euo pipefail

cargo build --release -p rever

scratch="${REVER_SCRATCH:-$PWD/var/xdg}"
mkdir -p "$scratch"/{config,state,data,cache}

vars=(XDG_CONFIG_HOME="$scratch/config" XDG_STATE_HOME="$scratch/state" XDG_DATA_HOME="$scratch/data" XDG_CACHE_HOME="$scratch/cache")

# the desktop's bus would start the keyring service on the user's real keyring
if [ "${REVER_KEYRING:-}" = scratch ]; then
    mkdir -p "$scratch/home" "$scratch/config/xdg-desktop-portal"
    printf '[preferred]\ndefault=gtk\n' >"$scratch/config/xdg-desktop-portal/portals.conf"
    mkdir -p "$scratch/runtime" && chmod 700 "$scratch/runtime"
    case "${WAYLAND_DISPLAY:-}" in
        "" | /*) ;;
        *) export WAYLAND_DISPLAY="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ;;
    esac
    # shellcheck disable=SC2016
    exec env -u GNOME_KEYRING_CONTROL "${vars[@]}" HOME="$scratch/home" XDG_RUNTIME_DIR="$scratch/runtime" dbus-run-session -- sh -c '
        printf %s "$DBUS_SESSION_BUS_ADDRESS" >"$HOME/bus"
        printf test | gnome-keyring-daemon --unlock --components=secrets >/dev/null
        exec target/release/rever "$@"' sh "$@"
fi

echo "no desktop bus: for Open Folder set REVER_KEYRING=scratch" >&2
exec env "${vars[@]}" DBUS_SESSION_BUS_ADDRESS="unix:path=$scratch/no-bus" target/release/rever "$@"
