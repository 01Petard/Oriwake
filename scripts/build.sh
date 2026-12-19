#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked "$@"
app="dist/WaLi-Skydive.app"
offline=""
for arg in "$@"; do
    if [[ "$arg" == --offline || "$arg" == --frozen ]]; then offline=--offline; fi
done
bash scripts/bundle-speech.sh "$app/Contents" "$offline"
mkdir -p "$app/Contents/MacOS"
cp resources/Info.plist "$app/Contents/"
cp target/release/wali-skydive "$app/Contents/MacOS/"
codesign --force --sign - "$app"
codesign --verify --strict --deep "$app"
