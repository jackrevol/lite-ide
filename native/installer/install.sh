#!/bin/sh
set -eu
pid="$1"
staging="$2"
target="$3"
ready="$4"
failure="$5"
relaunch="$6"
parent=$(/usr/bin/dirname "$target")
case "$staging" in "$parent"/.lite-ide-update-*) ;; *) exit 1;; esac
staged="$staging/Lite IDE.app"
backup="$staging/previous.app"
moved=0
installed=0
recover() {
  trap - EXIT
  printf '%s\n' 'The app update could not finish. The previous version was restored when possible.' > "$failure"
  if [ "$installed" = 1 ]; then /bin/mv "$target" "$staging/failed.app" || true; fi
  if [ "$moved" = 1 ]; then /bin/mv "$backup" "$target" || true; fi
  if [ "$relaunch" = 1 ] && ! kill -0 "$pid" 2>/dev/null; then /usr/bin/open "$target" || true; fi
  exit 1
}
trap recover EXIT
kill -0 "$pid"
printf ready > "$ready"
count=0
while [ ! -f "$ready.go" ]; do
  count=$((count + 1))
  if [ "$count" -gt 30 ]; then exit 1; fi
  sleep 1
done
count=0
while kill -0 "$pid" 2>/dev/null; do
  count=$((count + 1))
  if [ "$count" -gt 300 ]; then exit 1; fi
  sleep 1
done
/usr/bin/codesign --verify --deep --strict "$staged"
# 첫 실행을 허용한 앱의 자체 업데이트입니다. 검증한 새 앱의 다운로드 격리만 해제합니다.
# 심볼릭 링크는 링크 자체를 처리해 앱 밖의 파일을 변경하지 않습니다.
/usr/bin/xattr -drs com.apple.quarantine "$staged"
/bin/mv "$target" "$backup"
moved=1
/bin/mv "$staged" "$target"
installed=1
if [ "$relaunch" = 1 ]; then /usr/bin/open "$target"; fi
trap - EXIT
# 검증한 동일 부모 디렉터리의 업데이트 임시 폴더만 정리합니다.
/bin/rm -rf -- "$staging"
