#!/bin/bash
# Makes the installer app with a signed release in it.
# Run: bash installer/pack.sh DIR [windows]    DIR: manifest.json, its .minisig and the .tar.gz of one release
# Without "windows": for the computer it runs on. "windows" on a Mac or Linux needs mingw-w64, nsis and
# rustup target add x86_64-pc-windows-gnu.
# Needs cargo-tauri 2 (cargo install tauri-cli --version 2.13.1 --locked), or it in installer/target/tools.
# MAC_SIGN_AS="Developer ID Application: NAME (TEAM)": the Mac app is signed with this certificate of the
# keychain (security find-identity -v -p codesigning). Without it: signed by nobody, and a Mac that got it
# from the internet refuses to open it. The name is not in the repo: it is the owner's.
# MAC_NOTARY_PROFILE=NAME, with MAC_SIGN_AS: Apple checks the signed app and its answer is put into the app,
# so that a Mac opens it without a warning. NAME: a login saved with
# xcrun notarytool store-credentials NAME --team-id TEAM (asks for an app-specific password itself).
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
export LC_ALL=en_US.UTF-8 # makensis on a Mac crashes in "C"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home" # else the path with your user name is in the program
TARGET=()
[ "${2:-}" != windows ] || TARGET=(--target x86_64-pc-windows-gnu --bundles nsis)
SIGN=
if [ -n "${MAC_SIGN_AS:-}" ] && [ "${2:-}" != windows ]; then
    # codesign gets the number of the certificate: it does not find a name with a letter outside ASCII in it
    SIGN=$(security find-identity -v -p codesigning | awk -v n="$MAC_SIGN_AS" 'index($0, n) { print $2; exit }')
    [ -n "$SIGN" ] || { echo "no certificate \"$MAC_SIGN_AS\" in the keychain" >&2; exit 1; }
fi
CONFIG=$(python3 -c 'import json,sys
name, slug, version, sign = sys.argv[1:]
c = {"productName": name + " Installer", "identifier": "org." + slug + ".installer", "version": version}
if sign:
    c["bundle"] = {"macOS": {"signingIdentity": sign}}
print(json.dumps(c))' "$NAME" "$SLUG" "$VERSION" "$SIGN")
cargo tauri build ${TARGET[@]+"${TARGET[@]}"} --config "$CONFIG"

if [ -n "$SIGN" ] && [ -n "${MAC_NOTARY_PROFILE:-}" ]; then
    APP="../target/release/bundle/macos/$NAME Installer.app"
    SENT=$(mktemp -d)
    trap 'rm -rf "$SENT"' EXIT
    # Apple takes a zip. The answer goes into the app itself, so the zip to hand out is made after this
    ditto -c -k --keepParent "$APP" "$SENT/app.zip"
    xcrun notarytool submit "$SENT/app.zip" --keychain-profile "$MAC_NOTARY_PROFILE" --wait | tee "$SENT/answer"
    grep -q "status: Accepted" "$SENT/answer" || { echo "Apple did not accept the app: xcrun notarytool log ID --keychain-profile $MAC_NOTARY_PROFILE" >&2; exit 1; }
    xcrun stapler staple "$APP"
    xcrun stapler validate "$APP"
fi
