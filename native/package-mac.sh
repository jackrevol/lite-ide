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
