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
codesign --force --sign - "$lib"
unzip -qo "$cache/chinese.zip" -d "$contents/Resources"
cp resources/{LICENSE-2.0.txt,Speech-NOTICE.txt} "$contents/Resources/"
