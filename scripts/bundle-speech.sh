#!/bin/bash
# CI notarization needs the hardened runtime and secure timestamps on every
# piece of nested code; local builds keep --timestamp=none (stable TCC identity).
sign_args=(--timestamp=none)
if [[ "${CODESIGN_HARDENED:-}" == "1" ]]; then
    sign_args=(--options runtime --timestamp)
fi
# Only build-time downloads. The app itself never fetches speech assets.
set -euo pipefail
contents="$1"
cache="target/speech"
mkdir -p "$cache" "$contents/Frameworks" "$contents/Resources"
checked() {
    local filename="$1" sha="$2" url="$3"
    mkdir -p "$cache/$(dirname "$filename")"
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
codesign --force --sign "${CODESIGN_IDENTITY:--}" "${sign_args[@]}" "$lib"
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
    # Silero VAD (2.3 MB) for duplex barge-in. The upstream k2-fsa release is
    # unreachable from some networks, so pin the identical file from a mirror
    # by hash.
    checked silero_vad.onnx 2623a2953f6ff3d2c1e61740c6cdb7168133479b267dfef114a4a3cc5bdd788f \
        https://hf-mirror.com/deepghs/silero-vad-onnx/resolve/main/silero_vad.onnx "${2:-}"
    # MeloTTS zh-en int8 (VITS, ~54 MB) for neural sentence streaming TTS.
    tts_repo=https://hf-mirror.com/csukuangfj/vits-melo-tts-zh_en/resolve/main
    checked tts-melo/model.int8.onnx f085f5079e05f039b800aeb542f5253c26a303211b0c6465d0d9387977855a63 "$tts_repo/model.int8.onnx" "${2:-}"
    checked tts-melo/lexicon.txt 7236884b02435ac5d10cf69b4be40a61b45aa676b5300f0e412f185748fee528 "$tts_repo/lexicon.txt" "${2:-}"
    checked tts-melo/tokens.txt d18664a7e12bd7ea1022ddaf951e534e136815016c5a809d6b64156bffb4369d "$tts_repo/tokens.txt" "${2:-}"
    checked tts-melo/date.fst eb8aa079ae3cb81d8f4404992f39d61a0cb990947512b5b8d1e54d1f6980e718 "$tts_repo/date.fst" "${2:-}"
    checked tts-melo/number.fst 743f402181fcfebf76cc2f0546b71fa26476e626fbe4e460fb7b4c3a7a8bd5bd "$tts_repo/number.fst" "${2:-}"
    checked tts-melo/phone.fst 1ac2b6fa56b1442320c4de7db08353bab8963a2b57f365eebcdd3a2d3562f8d7 "$tts_repo/phone.fst" "${2:-}"
    checked tts-melo/new_heteronym.fst ca14b2127e27baa571664e4bb791e143e7425f56a6bc29db08d74f97e6aa4e29 "$tts_repo/new_heteronym.fst" "${2:-}"
    checked tts-melo/dict/jieba.dict.utf8 3043b77068e09c9904f27cad82f12b6ebe9dbdb5aeff3b25e45ab7f9c1122b55 "$tts_repo/dict/jieba.dict.utf8" "${2:-}"
    checked tts-melo/dict/hmm_model.utf8 f17790586ac86dd048c8adffed052c4bd2b28ed0682972c1275e59040c0589a7 "$tts_repo/dict/hmm_model.utf8" "${2:-}"
    checked tts-melo/dict/idf.utf8 dbd1e03d72b2263cc8d84a4304ed77677eed9e7deaf43a1a5133bbba9733b535 "$tts_repo/dict/idf.utf8" "${2:-}"
    checked tts-melo/dict/stop_words.utf8 b788b8a939d2e2fe079abd579ea98f12f9fb84370bfd0dddd81bb9381f7ab42c "$tts_repo/dict/stop_words.utf8" "${2:-}"
    checked tts-melo/dict/user.dict.utf8 495bbf49270408a1234690e1e6a97328f30a482a7a72aa769e8a12e8714b0c62 "$tts_repo/dict/user.dict.utf8" "${2:-}"
    checked tts-melo/dict/pos_dict/char_state_tab.utf8 28b7be1dd7369766a51445af4d42e9a2ba4bf374c13be5bc1ca7721e27271dbb "$tts_repo/dict/pos_dict/char_state_tab.utf8" "${2:-}"
    checked tts-melo/dict/pos_dict/prob_emit.utf8 c33c4cb7edf3b3a5947df7209b6e9f267eae1f21335d9e2bd2521ea07105457a "$tts_repo/dict/pos_dict/prob_emit.utf8" "${2:-}"
    checked tts-melo/dict/pos_dict/prob_start.utf8 13623ea0e9300bdb597cb2da28770b7b385d6c0098d66e516083fb01b6bd5d96 "$tts_repo/dict/pos_dict/prob_start.utf8" "${2:-}"
    checked tts-melo/dict/pos_dict/prob_trans.utf8 f22363e2307408293d180c6f9f6b5cb75879d52f722f7764fa2d3d0ae2400236 "$tts_repo/dict/pos_dict/prob_trans.utf8" "${2:-}"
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
    mkdir -p "$contents/Resources/sense" "$contents/Resources/vad" "$contents/Resources/tts"
    cp "$cache"/{model.int8.onnx,tokens.txt} "$contents/Resources/sense/"
    cp "$cache/silero_vad.onnx" "$contents/Resources/vad/"
    cp -R "$cache/tts-melo/." "$contents/Resources/tts/"
    for lib in libonnxruntime libsherpa-onnx-c-api; do
        cp "$cache/$lib.dylib" "$contents/Frameworks/"
        codesign --force --sign "${CODESIGN_IDENTITY:--}" "${sign_args[@]}" "$contents/Frameworks/$lib.dylib"
    done
fi

helper="$contents/MacOS/wali-apple-speech"
sdk=$(xcrun --sdk macosx --show-sdk-version 2>/dev/null || true)
if [[ "${sdk%%.*}" =~ ^[0-9]+$ ]] && (( ${sdk%%.*} >= 26 )); then
    mkdir -p "$contents/MacOS"
    xcrun --sdk macosx swiftc -parse-as-library -O -target "$(uname -m)-apple-macosx15.0" \
        src/native/voice/AppleSpeech.swift -o "$helper"
    codesign --force --sign "${CODESIGN_IDENTITY:--}" "${sign_args[@]}" "$helper"
elif [[ -f "$helper" ]]; then
    mv "$helper" "$cache/wali-apple-speech.previous"
fi
