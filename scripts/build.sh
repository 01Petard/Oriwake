#!/bin/bash
# [INPUT]: Cargo 发布产物、应用资源与签名身份。
# [OUTPUT]: 生成并验证 dist/WaLi-Skydive.app。
# [POS]: 本地与发布工作流共用的打包入口。
# [PROTOCOL]: Update this header on change, then check AGENTS.md
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked "$@"
destination="dist/WaLi-Skydive.app"
# TCC (辅助功能/录屏/文件访问) keys on the code-signing requirement. An ad-hoc
# signature changes its cdhash on every rebuild, so macOS treats each build as a
# brand-new app and forgets the grants. Use a stable local certificate instead.
previous_requirement=""
if [[ -d "$destination" ]]; then
    previous_requirement="$(codesign -d -r- "$destination" 2>&1 | grep "^designated =>" || true)"
fi
identity="${CODESIGN_IDENTITY:-}"
if [[ -z "$identity" ]]; then
    identity="$(security find-identity -v -p codesigning 2>/dev/null \
        | awk -F'"' '/Developer ID Application/ {print $2; exit}')"
fi
if [[ -z "$identity" ]]; then
    identity="$(security find-identity -v -p codesigning 2>/dev/null \
        | awk -F'"' '/Apple Development/ {print $2; exit}')"
fi
if [[ -z "$identity" ]]; then
    if [[ "$previous_requirement" == *"certificate "* ]]; then
        echo "Cannot access a signing identity. Keeping the signed app intact to preserve macOS permissions." >&2
        exit 1
    fi
    echo "warning: no code-signing certificate found; falling back to ad-hoc (permissions reset on every rebuild)" >&2
    identity="-"
fi
echo "signing with: $identity"
# Local builds keep --timestamp=none for a stable TCC identity. CI notarization
# sets CODESIGN_HARDENED=1 to require the hardened runtime and a secure timestamp.
sign_args=(--timestamp=none)
if [[ "${CODESIGN_HARDENED:-}" == "1" ]]; then
    sign_args=(--options runtime --timestamp)
fi
# 在独立目录签名并验证，成功后再替换旧应用。
mkdir -p dist
stage="$(mktemp -d dist/.build.XXXXXXXX)"
app="$stage/WaLi-Skydive.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp resources/Info.plist "$app/Contents/"
cp resources/logo/AppIcon.icns "$app/Contents/Resources/"
cp target/release/wali-skydive "$app/Contents/MacOS/"
# Record the compiler output before codesign changes the Mach-O signature.
# This allows a rebuild to be checked against the installed app bundle.
shasum -a 256 target/release/wali-skydive > "$app/Contents/Resources/build-source.sha256"
codesign --force --sign "$identity" "${sign_args[@]}" "$app/Contents/MacOS/wali-skydive"
codesign --force --sign "$identity" "${sign_args[@]}" "$app"
codesign --verify --strict --deep "$app"

# 限定随包文件。额外资源需要显式列入发布清单。
unexpected="$(cd "$app/Contents" && find . ! -type d \
    ! -path './Info.plist' ! -path './MacOS/wali-skydive' \
    ! -path './Resources/AppIcon.icns' ! -path './Resources/build-source.sha256' \
    ! -path './_CodeSignature/CodeResources' -print)"
if [[ -n "$unexpected" ]]; then
    printf '应用包包含清单外文件\n%s\n' "$unexpected" >&2
    exit 1
fi
du -sh "$app"

if [[ -n "$previous_requirement" && "$previous_requirement" != "$(codesign -d -r- "$app" 2>&1 | grep "^designated =>")" ]]; then
    echo "Warning: signing requirement changed. Remove the old Screen Recording entry and authorize $destination again if macOS rejects capture." >&2
fi

if [[ -d "$destination" ]]; then
    mv "$destination" "$stage/previous"
fi
if ! mv "$app" "$destination"; then
    if [[ -d "$stage/previous" ]]; then mv "$stage/previous" "$destination"; fi
    exit 1
fi
rm -rf "$stage"
echo "Installed current build: $destination"
cat "$destination/Contents/Resources/build-source.sha256"
