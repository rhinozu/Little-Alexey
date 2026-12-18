#!/usr/bin/env bash
# Isolated updater check: throwaway keys in a temporary folder (deleted at the end), a fake signed
# "installer", manifests for every case, the real plugin from Cargo. No GitHub, no real key.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cli="npx --yes @tauri-apps/cli@2.13.1"
cd "$work"
CI=true $cli signer generate --ci -p "" -w "$work/test.key" >/dev/null
CI=true $cli signer generate --ci -p "" -w "$work/other.key" >/dev/null
head -c 2000000 /dev/urandom > new.exe
cp new.exe corrupted.exe; printf 'X' | dd of=corrupted.exe bs=1 seek=1000 conv=notrunc 2>/dev/null
cp new.exe foreign.exe
TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" $cli signer sign -f "$work/test.key" -p "" new.exe >/dev/null
TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" $cli signer sign -f "$work/other.key" -p "" foreign.exe >/dev/null
sig() { tr -d '\n' < "$1"; }
manifest() { # name version file signature platform
  printf '{"version":"%s","notes":"Тестовое обновление","pub_date":"2026-12-17T12:00:00Z","platforms":{"%s":{"signature":"%s","url":"BASE/%s"}}}' "$2" "$5" "$4" "$3" > "$1"
}
manifest latest.json 0.9.1 new.exe "$(sig new.exe.sig)" windows-x86_64
manifest corrupted.json 0.9.1 corrupted.exe "$(sig new.exe.sig)" windows-x86_64
manifest unsigned.json 0.9.1 new.exe "" windows-x86_64
manifest foreign.json 0.9.1 foreign.exe "$(sig foreign.exe.sig)" windows-x86_64
manifest older.json 0.8.1 new.exe "$(sig new.exe.sig)" windows-x86_64
manifest same.json 0.9.0 new.exe "$(sig new.exe.sig)" windows-x86_64
manifest incompatible.json 0.9.1 new.exe "$(sig new.exe.sig)" darwin-aarch64
rm -f test.key other.key other.key.pub   # private keys are not needed any more
cd "$here"
cargo build -q --release
# The server's address is only known at run time: the program replaces BASE when serving manifests.
"$here/target/release/little-alexey-updater-check" "$work"
