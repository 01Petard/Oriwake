#!/bin/bash
# Synthetic audio only. No access to the microphone or other applications.
set -euo pipefail
cd "$(dirname "$0")/.."
dir=$(mktemp -d)
trap 'rm -f "$dir/test.aiff" "$dir/test.f32"; rmdir "$dir"' EXIT
say -v Tingting -o "$dir/test.aiff" '点击预览'
ffmpeg -v error -i "$dir/test.aiff" -ar 48000 -ac 1 -f f32le "$dir/test.f32"
dist/WaLi-Skydive.app/Contents/MacOS/wali-skydive --speech-check "$dir/test.f32"
