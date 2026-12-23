#!/bin/sh
# macOS용 libhangul을 Xcode Command Line Tools로 빌드합니다.
set -eu
cd "$(dirname "$0")"
arch=$1
out=$2
mkdir -p "$out"
tar -xzf source.tar.gz -C "$out" hangul
cd "$out"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"
xcrun --sdk macosx clang -arch "$arch" -O3 -DNDEBUG -DHAVE_GLOB_H \
  -dynamiclib -install_name @rpath/libhangul.1.dylib \
  -compatibility_version 1.0.0 -current_version 1.1.0 \
  hangul/hangulctype.c hangul/hangulinputcontext.c hangul/hangulkeyboard.c hangul/hanja.c \
  -o libhangul.1.dylib
