#!/bin/bash
# Only build-time downloads. The app itself never fetches speech assets.
set -euo pipefail
contents="$1"
cache="target/speech"
mkdir -p "$cache" "$contents/Frameworks" "$contents/Resources"
checked() {
    local filename="$1" sha="$2" url="$3"
    if [[ ! -f "$cache/$filename" ]]; then
        if [[ "${4:-}" == "--offline" ]]; then
            echo "Missing $cache/$filename. Run scripts/build.sh once with network access." >&2
            exit 1
        fi
        curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 "$url" -o "$cache/$filename.download"
        echo "$sha  $cache/$filename.download" | shasum -a 256 -c -
        mv "$cache/$filename.download" "$cache/$filename"
    fi
    echo "$sha  $cache/$filename" | shasum -a 256 -c -
}
checked vosk.jar 9e38e96e4448a41d889bb254b2f8424945554945c6e77e1cd97a3d8633fac2ba \
    https://repo.maven.apache.org/maven2/com/alphacephei/vosk/0.3.45/vosk-0.3.45.jar "${2:-}"
checked chinese.zip 8fc4e24c5a6b108d2d0e8466f3c57b1464d5147d927de410b6226de0f1c2ac52 \
    https://hf-mirror.com/xushunbin/vosk-model-cn-kaldi-multicn-0.15/resolve/main/vosk-model-cn-kaldi-multicn-0.15.zip "${2:-}"
lib="$contents/Frameworks/libvosk.dylib"
unzip -p "$cache/vosk.jar" darwin/libvosk.dylib > "$lib"
chmod 755 "$lib"
codesign --force --sign "${CODESIGN_IDENTITY:--}" --timestamp=none "$lib"
# Extract the vosk model once into the build cache; staging then uses APFS
# clones (zero-copy), so a rebuild needs no extra scratch space on a full disk.
model="vosk-model-cn-kaldi-multicn-0.15"
if [[ ! -d "$cache/$model" ]]; then
    rm -rf "$cache/$model.tmp"
    unzip -qo "$cache/chinese.zip" -d "$cache/$model.tmp"
    mv "$cache/$model.tmp/$model" "$cache/$model"
    rm -rf "$cache/$model.tmp"
fi
cp -cR "$cache/$model" "$contents/Resources/" 2>/dev/null ||
    cp -R "$cache/$model" "$contents/Resources/"
cp resources/{LICENSE-2.0.txt,Speech-NOTICE.txt} "$contents/Resources/"

if [[ "$(uname -m)" == arm64 ]]; then
    repo=https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main
    checked model.int8.onnx c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51 "$repo/model.int8.onnx" "${2:-}"
    checked tokens.txt f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc "$repo/tokens.txt" "${2:-}"
    if [[ ! -f "$cache/libonnxruntime.dylib" || ! -f "$cache/libsherpa-onnx-c-api.dylib" ]]; then
        if [[ "${2:-}" == --offline ]]; then echo "Missing sherpa-onnx 2.0.1 libraries in $cache" >&2; exit 1; fi
        curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 https://registry.npmjs.org/sherpa-onnx-darwin-arm64/-/sherpa-onnx-darwin-arm64-2.0.1.tgz -o "$cache/sherpa.tgz"
        [[ "$(openssl dgst -sha512 -binary "$cache/sherpa.tgz" | openssl base64 -A)" == 'agXmbbwiVPUSMViMhWhYAt59iG21ui7x6HxQFU35XzHOfQe9x6Pg9V160Pzak/66x0ePMjixsLUtMaaUrLfCwQ==' ]]
        for lib in libonnxruntime libsherpa-onnx-c-api; do
            tar -xOf "$cache/sherpa.tgz" "package/$lib.dylib" > "$cache/$lib.dylib"
        done
    fi
    echo "b0613d0ae53199a83b05fa48e169211498e9d40d54beaa372068ebe5ec5b0929  $cache/libonnxruntime.dylib" | shasum -a 256 -c -
    echo "08874710fd7e215a0d6724d43f05626e59807642b63db7766fe7577737592b2c  $cache/libsherpa-onnx-c-api.dylib" | shasum -a 256 -c -
    mkdir -p "$contents/Resources/sense"
    cp "$cache"/{model.int8.onnx,tokens.txt} "$contents/Resources/sense/"
    for lib in libonnxruntime libsherpa-onnx-c-api; do
        cp "$cache/$lib.dylib" "$contents/Frameworks/"
        codesign --force --sign "${CODESIGN_IDENTITY:--}" --timestamp=none "$contents/Frameworks/$lib.dylib"
    done
fi

helper="$contents/MacOS/wali-apple-speech"
sdk=$(xcrun --sdk macosx --show-sdk-version 2>/dev/null || true)
if [[ "${sdk%%.*}" =~ ^[0-9]+$ ]] && (( ${sdk%%.*} >= 26 )); then
    mkdir -p "$contents/MacOS"
    xcrun --sdk macosx swiftc -parse-as-library -O -target "$(uname -m)-apple-macosx15.0" \
        src/native/voice/AppleSpeech.swift -o "$helper"
    codesign --force --sign "${CODESIGN_IDENTITY:--}" --timestamp=none "$helper"
elif [[ -f "$helper" ]]; then
    mv "$helper" "$cache/wali-apple-speech.previous"
fi
