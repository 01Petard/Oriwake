#!/bin/bash
# Synthetic audio only. No access to the microphone or other applications.
set -euo pipefail
cd "$(dirname "$0")/.."
dir=$(mktemp -d)
trap 'rm -f "$dir/test.aiff" "$dir/test.f32"; rmdir "$dir"' EXIT
record() {
    say -v Tingting -o "$dir/test.aiff" "$1"
    ffmpeg -y -v error -i "$dir/test.aiff" -ar 48000 -ac 1 -f f32le "$dir/test.f32"
}
app=dist/WaLi-Skydive.app/Contents/MacOS/wali-skydive
if [[ "${1:-}" == --mixed ]]; then
    record '用 Rust 写一个 HTTP 服务'
    WALI_ASR=vosk "$app" --speech-transcribe "$dir/test.f32"
    result=$(WALI_ASR=sense "$app" --speech-transcribe "$dir/test.f32")
    echo "$result"
    grep -iq HTTP <<<"$result"
elif [[ "${1:-}" == --browser ]]; then
    phrase='打开谷歌浏览器使用百度搜索'
    record "$phrase"
    "$app" --speech-command-check "$dir/test.f32" "$phrase"
elif [[ "${1:-}" == --fill ]]; then
    for phrase in '在搜索框输入测试文字' '打开访达然后在搜索框输入测试文字'; do
        record "$phrase"
        "$app" --speech-command-check "$dir/test.f32" "$phrase"
    done
elif [[ "${1:-}" == --vad ]]; then
    record '点击预览'
    "$app" --vad-check "$dir/test.f32"
    ffmpeg -y -v error -f lavfi -i anullsrc=r=48000:cl=mono -t 1 -f f32le "$dir/silence.f32"
    "$app" --vad-silence "$dir/silence.f32"
elif [[ "${1:-}" == --tts ]]; then
    "$app" --tts-check '你好，瓦力。打开访达。' "$dir/tts-zh.wav"
    "$app" --tts-check 'hello world, run cargo build' "$dir/tts-en.wav"
    afinfo "$dir/tts-zh.wav" | grep -E "duration|data format" | head -2
else
    record '点击预览'
    "$app" --speech-check "$dir/test.f32"
fi
