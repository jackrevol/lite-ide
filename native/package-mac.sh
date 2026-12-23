#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if ! command -v cargo >/dev/null; then
  . "$HOME/.cargo/env"
fi
case "$1" in
  arm64) target=aarch64-apple-darwin ;;
  *) echo 'macOS 설치 파일은 Apple Silicon(arm64)용으로만 만듭니다.' >&2; exit 1 ;;
esac
cargo build --manifest-path native/Cargo.toml --locked --release --target "$target"
version=$(awk -F'"' '/^version = / {print $2;exit}' native/Cargo.toml)
mkdir -p release
staging=$(mktemp -d "$PWD/release/.staging.XXXXXXXX")
bundle="$staging/Lite IDE.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "${CARGO_TARGET_DIR:-native/target}/$target/release/lite-ide-native" "$bundle/Contents/MacOS/Lite IDE"
cp resources/icon.icns LICENSE "$bundle/Contents/Resources/"
exe="$bundle/Contents/MacOS/Lite IDE"
libdir=$(otool -l "$exe" | sed -n 's/^ *path \(.*\/libhangul\) (offset [0-9]*).*$/\1/p')
test -n "$libdir" && test -f "$libdir/libhangul.1.dylib" || { echo "libhangul 경로 오류" >&2; exit 1; }
mkdir -p "$bundle/Contents/Frameworks"
lib="$bundle/Contents/Frameworks/libhangul.1.dylib"
cp "$libdir/libhangul.1.dylib" "$lib"
cp -R native/vendor/libhangul "$bundle/Contents/Resources/"
install_name_tool -delete_rpath "$libdir" "$exe"
otool -L "$exe" | grep -F '@rpath/libhangul.1.dylib'
codesign --force --sign - "$lib"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Lite IDE</string>
  <key>CFBundleIdentifier</key><string>dev.jackrevol.liteide</string>
  <key>CFBundleExecutable</key><string>Lite IDE</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$bundle/Contents/Info.plist"
codesign --force --sign - "$bundle"
codesign --verify --deep --strict "$bundle"
# 설치본 안의 동적 라이브러리만으로 실제 프로세스가 시작되는지 확인합니다.
printf '%s\n' '{"id":1,"method":"tools/list"}' | "$exe" --attachment-mcp "$staging/check.json" | grep -q resolve_attachment
disk="release/Lite-IDE-$version-mac-$1.dmg"
ln -s /Applications "$staging/Applications"
hdiutil create -quiet -ov -format UDZO -fs HFS+ -volname "Lite IDE" -srcfolder "$staging" "$disk"
hdiutil verify -quiet "$disk"
mkdir -p "release/mac-$1"
destination="release/mac-$1/Lite IDE.app"
if [ -e "$destination" ]; then
  mv "$destination" "$staging/previous.app"
fi
mv "$bundle" "$destination"
codesign --verify --deep --strict "$destination"
node -e 'require("node:fs").rmSync(process.argv[1], {recursive:true})' "$staging"
