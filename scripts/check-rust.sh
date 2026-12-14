#!/usr/bin/env bash
# Shared from DeckyKit (shared/build/check-rust.sh): change it there, then `kit sync`.
#
# Every Rust check of a backend, the same in CI and on the owner's PC: format, clippy -D warnings (Linux, and Windows
# when run there), the tests, the aarch64 build when plugin.json declares an aarch64 backend, cargo deny.
# Run from the plugin's root (its Rust is in backend/) or with the workspace folder as $1.
# - On Linux (CI, WSL with cargo): the tests run here; as root also the root-only ones (`--ignored owners`).
# - On Windows (Git Bash): tests on Windows, then the Linux tests built for musl and run in WSL, the root-only ones
#   as WSL's root (DeckyReloaded's scripts/dev/check-rust.sh does the same).
# Ends with "ALL OK" or "FAIL: ..." and exits non-zero on a failure.
set -uo pipefail
root="${1:-backend}"
[ -f "$root/Cargo.toml" ] || { echo "FAIL: no $root/Cargo.toml"; exit 1; }
cd "$root"
musl=x86_64-unknown-linux-musl
failed=()
windows=0
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) windows=1 ;; esac

cargo fmt --all -- --check >/dev/null || failed+=("cargo fmt (run: cargo fmt --all in $root)")
cargo clippy --all-targets --locked -q --target $musl -- -D warnings || failed+=("clippy (Linux)")
[ $windows = 1 ] && { cargo clippy --all-targets --locked -q -- -D warnings || failed+=("clippy (Windows)"); }

passed() { echo "$1" | grep -E "test result|panicked"; ! echo "$1" | grep -qE "test result: FAILED|panicked|^error(\[|:)"; }
if [ $windows = 0 ]; then
    out=$(cargo test --workspace --locked 2>&1)
    passed "$out" || failed+=("tests (Linux)")
    if [ "$(id -u)" = 0 ]; then
        out=$(cargo test --workspace --locked -- --ignored owners 2>&1)
        passed "$out" || failed+=("owners (root)")
    elif command -v sudo >/dev/null && sudo -n true 2>/dev/null; then
        list=$(cargo test --workspace --locked --no-run --message-format=json 2>/dev/null \
            | grep -o '"executable":"[^"]*"' | sed -e 's/"executable":"//' -e 's/"$//' | grep -E -- '-[0-9a-f]{16}$')
        out=$(for t in $list; do sudo -n env UNPRIVILEGED_UID="$(id -u)" "$t" --ignored owners 2>&1; done)
        passed "$out" || failed+=("owners (root)")
    fi
else
    out=$(cargo test --workspace --locked 2>&1)
    passed "$out" || failed+=("tests (Windows)")
    list=$(mktemp)
    cargo test --workspace --locked --target $musl --no-run --message-format=json 2>/dev/null \
        | grep -o '"executable":"[^"]*"' \
        | sed -e 's/"executable":"//' -e 's/"$//' -e 's#\\\\#/#g' -e 's#^\([A-Za-z]\):#/mnt/\L\1#' \
        | grep -E -- '-[0-9a-f]{16}$' > "$list"  # test harnesses only
    [ -s "$list" ] || failed+=("no Linux test binaries built")
    script='ok=0; while IFS= read -r t; do r=$("$t" 2>&1 | grep -E "test result|panicked"); echo "Linux $(basename "$t"): $r";
            echo "$r" | grep -q "test result: ok" || ok=1; done; exit $ok'
    MSYS_NO_PATHCONV=1 wsl.exe -e bash -c "$script" < "$list" || failed+=("tests (Linux, WSL)")
    user=$(MSYS_NO_PATHCONV=1 wsl.exe -e id -u | tr -d '\r')
    owners=$(MSYS_NO_PATHCONV=1 wsl.exe -u root -e env UNPRIVILEGED_UID="$user" \
        bash -c 'ok=0; while IFS= read -r t; do r=$("$t" --ignored owners 2>&1 | grep -E "test result|panicked");
                 echo "root $(basename "$t"): $r"; echo "$r" | grep -q "test result: ok" || ok=1; done; exit $ok' < "$list")
    echo "$owners"
    echo "$owners" | grep -q "root" || failed+=("owners (root, WSL): nothing ran")
    echo "$owners" | grep -qE "FAILED|panicked" && failed+=("owners (root, WSL)")
    rm -f "$list"
fi

# aarch64 only when the plugin ships it (plugin.json "decky_reloaded.backend"); DeckyKit's own crates always
manifest=../plugin.json
if [ ! -f "$manifest" ] || grep -q '"aarch64"' "$manifest"; then
    cargo build --workspace --locked --release -q --target aarch64-unknown-linux-musl || failed+=("build (aarch64)")
fi
if command -v cargo-deny >/dev/null; then
    cargo deny --locked check 2>&1 | tail -1 | grep -q "advisories ok, bans ok, licenses ok, sources ok" || failed+=("cargo deny")
else
    echo "cargo deny not installed: skipped (cargo install cargo-deny --locked; CI runs it)"
fi

if [ ${#failed[@]} = 0 ]; then echo "ALL OK"; else printf 'FAIL: %s\n' "${failed[@]}"; exit 1; fi
