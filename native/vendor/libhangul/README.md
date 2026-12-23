# libhangul 0.2.0

Lite IDE는 macOS 두벌식 입력에 [libhangul](https://github.com/libhangul/libhangul/tree/7aa71a1477093f8e26598e702bb74a08d880bf51)을 동적 라이브러리로 사용합니다. 저작자 목록은 AUTHORS, GNU LGPL 2.1 전문은 COPYING에 있습니다. 라이브러리 소스는 수정하지 않았습니다.

`source.tar.gz`는 원본 저장소에서 다음 명령으로 추출한 라이브러리 소스와 헤더를 담고 있습니다.

```sh
git archive --format=tar.gz 7aa71a1477093f8e26598e702bb74a08d880bf51 -- hangul AUTHORS COPYING > source.tar.gz
```

Xcode Command Line Tools가 설치된 Mac에서 이 폴더를 쓰기 가능한 경로로 복사하고 `sh build.sh arm64 "$PWD/out"`을 실행하면 `out/libhangul.1.dylib`이 생성됩니다. 앱 복사본의 `Contents/Frameworks`에서 교체하고 라이브러리와 앱 순으로 다시 서명할 수 있습니다.
