#!/bin/bash
# Makes the installer app with a signed release in it, for the computer it runs on.
# Run: bash installer/pack.sh DIR    DIR: manifest.json, its .minisig and the .tar.gz of one release
# Needs cargo-tauri 2 (cargo install tauri-cli --version 2.13.1 --locked), or it in installer/target/tools.
set -euo pipefail
FROM=$(cd "${1:?which release?}" && pwd)
cd "$(dirname "$0")/window"
source ../../brand.env
export PATH="$PWD/../target/tools/bin:$PATH"
VERSION=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$FROM/manifest.json")
FILES=("$FROM"/manifest.json "$FROM"/*.minisig "$FROM"/*.tar.gz)
[ ${#FILES[@]} = 3 ] && [ -f "${FILES[1]}" ] && [ -f "${FILES[2]}" ] || { echo "$FROM: not one manifest, one .minisig, one .tar.gz" >&2; exit 1; }
rm -f release/*.json release/*.minisig release/*.tar.gz
cp "${FILES[@]}" release/
cargo tauri build --config "{\"productName\":\"$NAME Installer\",\"identifier\":\"org.$SLUG.installer\",\"version\":\"$VERSION\"}"
