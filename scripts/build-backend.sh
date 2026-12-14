#!/usr/bin/env bash
# Shared from DeckyKit (shared/build/build-backend.sh): change it there, then `kit sync`.
#
# Builds the Rust backend (backend/, package "backend") for every processor plugin.json lists in
# "decky_reloaded.backend" and puts each at the path given there (bin/backend-<cpu>), checked to be an ELF program
# for that processor. Also checks that main.py is still drl-plugin's shim (backend/drl-plugin/shim/main.py), which
# runs the backend on Decky Loader. Run from the plugin's root; needs rustup and Node.js, no C compiler.
set -euo pipefail
cd "$(dirname "$0")/.."
cmp -s backend/drl-plugin/shim/main.py main.py || { echo "FAIL: main.py is not drl-plugin's shim (kit sync)"; exit 1; }

# "<cpu> <path>" per line; plugin.json is the one list the shim, the loader and the updater all read
targets=$(node -e 'const b = require("./plugin.json").decky_reloaded?.backend ?? {};
    for (const [cpu, path] of Object.entries(b)) console.log(cpu, path)')
[ -n "$targets" ] || { echo "FAIL: plugin.json has no decky_reloaded.backend"; exit 1; }

while read -r cpu path; do
    case "$cpu" in
        x86_64) machine=62 ;;
        aarch64) machine=183 ;;
        *) echo "FAIL: unknown processor in plugin.json: $cpu"; exit 1 ;;
    esac
    (cd backend && cargo build --release --locked -q --target "$cpu-unknown-linux-musl" -p backend)
    mkdir -p "$(dirname "$path")"
    cp "backend/target/$cpu-unknown-linux-musl/release/backend" "$path"
    # ELF magic, then e_machine (little-endian u16 at byte 18)
    [ "$(head -c 4 "$path" | od -An -c | tr -d ' ')" = '177ELF' ] || { echo "FAIL: $path is not an ELF program"; exit 1; }
    [ "$(od -An -tu2 -j18 -N2 "$path" | tr -d ' ')" = "$machine" ] || { echo "FAIL: $path is not for $cpu"; exit 1; }
    echo "$path ($cpu, $(wc -c < "$path") bytes)"
done <<< "$targets"
