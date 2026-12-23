#!/bin/sh
# 로컬 테스트 전용. 정식 패키지나 시스템 입력기를 변경하지 않습니다.
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || exit 1
work="$PWD/native/target/hangul-preview"
revision=7aa71a1477093f8e26598e702bb74a08d880bf51
mkdir -p "$work"
if [ ! -d "$work/src/.git" ]; then
  git clone -q https://github.com/libhangul/libhangul.git "$work/src"
  git -C "$work/src" checkout -q --detach "$revision"
fi
test "$(git -C "$work/src" rev-parse HEAD)" = "$revision"
cmake -S "$work/src" -B "$work/build" -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
  -DBUILD_TESTING=OFF -DENABLE_TOOLS=OFF -DBUILD_SHARED_LIBS=ON -DCMAKE_BUILD_TYPE=Release
cmake --build "$work/build" --target hangul -j 4
export LITE_HANGUL_PREVIEW=1
npm run build
name='Lite IDE Hangul'
destination="$PWD/release/$name.app"
mkdir -p release
stage=$(mktemp -d "$PWD/release/.hangul.XXXXXXXX")
app="$stage/$name.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Frameworks" "$contents/Resources"
version=$(awk -F'"' '/^version = / {print $2;exit}' native/Cargo.toml)
cp "${CARGO_TARGET_DIR:-native/target}/release/lite-ide-native" "$contents/MacOS/$name"
cp "$work/build/hangul/libhangul.1.dylib" "$contents/Frameworks/"
install_name_tool -delete_rpath "$work/build/hangul" "$contents/MacOS/$name"
cp resources/icon.icns LICENSE "$contents/Resources/"
cp "$work/src/COPYING" "$contents/Resources/libhangul-LGPL.txt"
cp "$work/src/AUTHORS" "$contents/Resources/libhangul-AUTHORS.txt"
echo "libhangul https://github.com/libhangul/libhangul/tree/$revision" > "$contents/Resources/libhangul-source.txt"
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundleIdentifier</key><string>dev.jackrevol.liteide.hangul-preview</string>
  <key>CFBundleExecutable</key><string>$name</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"
codesign --force --sign - "$contents/Frameworks/libhangul.1.dylib"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
if [ -e "$destination" ]; then
  mv "$destination" "$stage/previous.app"
fi
mv "$app" "$destination"
rm -rf "$stage"
echo "$destination"
