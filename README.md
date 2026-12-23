# Lite IDE

macOS와 Windows에서 Git Worktree별로 Codex를 실행하는 Rust 데스크톱 앱입니다. 두 운영체제가 [같은 소스](native/src)를 사용합니다. egui로 프로젝트·Worktree, Codex 작업, 변경 사항을 세 열로 표시합니다.

## 실행

설치된 앱에는 Git과 로그인한 Codex CLI가 필요합니다. 모델·한도·대화 조회에는 `codex app-server daemon start`와 `codex app-server proxy`를 지원하는 CLI가 필요합니다. 앱 자체는 Electron, 웹뷰, Node.js를 포함하지 않습니다. **브라우저 도구**를 사용하려면 Node.js와 npm, Chrome 또는 Edge가 필요합니다. 브라우저 도구 목록을 조회할 때는 Node.js를 실행하지 않습니다. 세션에서 처음 브라우저를 사용할 때 Playwright MCP를 실행하고, 브라우저를 닫거나 도구 연결이 끝나면 종료합니다. 로컬 Playwright MCP가 없으면 npx가 고정 버전의 도구를 처음 실행할 때 내려받습니다. 환경 설정에서 브라우저를 끌 수 있습니다.

소스에서 실행할 때는 Rust stable과 플랫폼 빌드 도구를 설치해 주세요. macOS에서는 Xcode Command Line Tools, Windows에서는 Visual Studio C++ 빌드 도구와 Windows SDK를 사용합니다.

```sh
cargo run --manifest-path native/Cargo.toml --release --locked -- .
```

Node.js 24가 있으면 저장소 루트에서 아래 명령도 사용할 수 있습니다. 네이티브 실행과 빌드에는 npm 패키지를 설치할 필요가 없습니다.

```sh
npm run dev
npm start -- /path/to/project
npm run build
npm run test:native
npm run test:ui
```

## 작업과 대화

1. 왼쪽 **프로젝트** 옆의 **＋**에서 로컬 폴더를 열거나 HTTPS 또는 SSH 주소로 저장소를 복제합니다. 프로젝트명이나 메인 탭 옆의 **＋**로 **새 작업**을 엽니다. 목적과 요구사항은 각각 입력할 수 있습니다. 두 항목을 비워 두면 첫 메시지를 보내지 않고 터미널을 엽니다. **고급 설정**에서 기준 브랜치와 새 브랜치 이름을 지정합니다.
2. **설정 → 프로젝트**에서 위임 방식, 서브에이전트 모델·추론 수준과 동시 실행 한도를 선택합니다. Startup 스크립트는 저장소 안의 상대 경로로 지정합니다. macOS는 셸 스크립트, Windows는 Git Bash의 .sh 또는 PowerShell의 .ps1을 실행합니다. 초기화가 실패하면 로그를 확인하고 재시도하거나 건너뛸 수 있습니다.
3. **새 대화 시작** 또는 현재 Worktree의 대화를 선택합니다. 메인 대화의 입력과 승인 요청은 Codex 터미널에서 처리합니다. 메인·서브 탭에서 대화와 명령 출력을 확인합니다. 서브에이전트에는 후속 지시와 중단을 요청할 수 있습니다.
4. **파일 첨부**, 파일 끌어 놓기 또는 클립보드 이미지로 첨부합니다. 입력의 `[파일#1]` 같은 참조를 작업별 MCP 도구가 해석합니다. 한 번에 20개, 파일당 50MB, 한 번에 총 100MB까지 지원합니다. 파일 첨부가 실패하면 원인을 해결한 뒤 **재시도**를 누릅니다. **첨부 목록**에서 파일 이름을 선택하면 저장된 참조를 다시 삽입합니다. **파일 경로 삽입**은 경로 문자열을 붙여 넣습니다.
5. Worktree나 탭을 바꿔도 터미널, 입력 및 출력이 유지됩니다. **프로세스**에서 실행 중인 터미널과 자식 프로세스를 확인하고 종료할 수 있습니다. 텍스트를 드래그해 복사할 수 있습니다. Codex 답변을 선택해 복사하거나 **화면 복사**를 누르면 최근 답변 원문과 대조해 화면 너비 때문에 생긴 줄바꿈과 들여쓰기를 제거합니다. 원문과 일치하지 않는 부분은 화면에 표시된 줄바꿈을 유지합니다.
6. 변경 사항에서 메인 레포와 서브레포를 전환하고 파일을 검색합니다. 변경 파일을 열면 스테이징 및 작업 폴더의 diff가 표시됩니다. 하단 **무시된 파일·폴더**에서 현재 폴더의 항목을 검색하고 하위 폴더를 탐색하거나 파일을 미리 볼 수 있습니다.
7. **작업 메뉴 → 작업 삭제**를 누르면 별도 확인 없이 백그라운드에서 해당 작업의 Codex·셸 터미널과 그 하위 프로세스를 강제 종료하고 시작 스크립트를 중단한 뒤 추가 Worktree, 미커밋 변경, 미추적·무시 파일, 전용 로컬 브랜치와 IDE 작업 기록을 삭제합니다. 삭제 중에도 다른 작업을 사용할 수 있습니다. 메인 저장소, 잠긴 Worktree, 다른 작업이 쓰는 브랜치, 원격 브랜치와 Codex 원본 대화는 보존합니다. 현재 Worktree 목록에 없는 작업은 **설정 → 일반 → 이전 작업 기록**에서 경로를 확인하고 개별 정리할 수 있습니다. 정리하면 앱에 저장된 해당 작업의 설정과 초안이 삭제되며 폴더, Git 브랜치와 Codex 원본 대화는 유지됩니다.
8. 왼쪽 아래 **Codex 사용량**에는 남은 한도와 초기화권이 표시됩니다. 제목을 누르면 초기화 시각과 가장 가까운 사용 기간을 확인할 수 있습니다. **이번 달 API 환산**은 로컬 Codex 기록에서 응답 ID 중복을 제거하고 기존 앱의 모델별 API 단가로 비용을 추정합니다. 구독 청구 금액과 다를 수 있습니다. **설정**에서 테마, 알림, 음원, 완료 세션 보관 기간, 브라우저와 자동 업데이트를 설정합니다.
9. 작업 목록과 탭에서 순환 화살표는 연결 중, 초록색 점은 연결됨, 회색 플러그는 연결 끊김을 뜻합니다. 대화가 시작되면 초록색 파형은 작업 중, 노란색 물음표는 질문·승인 대기, 파란색 체크는 작업 완료를 나타냅니다. 보라색 도구는 초기화 실행 중을 뜻합니다. 아이콘에 마우스를 올리면 상태를 확인할 수 있습니다. 완료된 서브 탭은 × 버튼으로, 현재 연결된 대화를 제외한 완료된 메인 세션 탭은 우클릭으로 닫습니다. 탭 메뉴에서 닫은 기록을 다시 표시할 수 있습니다.

터미널에서 작업 폴더 밖에 있는 로컬 문서와 이미지도 경로를 클릭해 열 수 있습니다. 절대 경로, `../`, `~/`, `file://` 링크를 지원합니다. 공백이 있는 경로는 `"../회의 자료.pdf"`처럼 따옴표로 감싸세요. 외부 JavaScript와 Python 파일은 텍스트 편집기로 엽니다.

### 서브레포 순서

**변경 사항**에서 서브레포 탭을 다른 탭 위로 드래그하세요. 탭이 다 보이지 않으면 오른쪽 화살표로 **전체 저장소**를 열고 목록에서 끌어 옮기세요. 메인 레포는 첫 번째에 고정됩니다. 프로젝트별 상대경로와 순서는 이 기기에 자동 저장되며 같은 프로젝트의 다른 Worktree와 새 세션에도 적용됩니다.

저장소를 추가하거나 삭제했다면 **변경 사항** 오른쪽의 새로고침을 누르세요. 현재 Worktree를 다시 탐색해 새 저장소를 끝에 추가하며 다른 Worktree에서 사용 중인 저장소의 순서는 유지합니다. 초기화 스크립트 실행 중에는 탐색을 기다립니다.

## 키보드 조작

| 동작 | macOS | Windows |
| --- | --- | --- |
| 설정 | ⌘ + , | Ctrl + , |
| 빠른 이동 | ⌘ + K | Ctrl + K |
| 새 작업 | ⌘ + N | Ctrl + N |
| 변경 사항 표시 또는 숨기기 | ⌘ + Shift + B | Ctrl + Shift + B |
| 터미널 출력 검색 | ⌘ + F | Ctrl + F |
| 검색 결과 다음 / 이전 | Enter / Shift + Enter | Enter / Shift + Enter |
| 입력 줄의 처음 / 끝 | ⌘ + ← / → | Home / End |
| Codex 입력 줄바꿈 | Shift + Enter 또는 Ctrl + Enter | Shift + Enter 또는 Ctrl + Enter |
| Codex 자동 재연결 실패 후 다시 시도 | Ctrl + R | Ctrl + R |

macOS에서도 위 앱 단축키에 ⌘ 대신 Ctrl을 쓸 수 있습니다. 터미널이 활성화된 동안 방향키, Tab, Shift + Tab, Esc, 숫자, 공백, Enter는 Codex 또는 셸로 전달됩니다. Codex 입력란을 클릭하면 해당 위치로 커서가 이동합니다. 출력 검색창을 연 채로 터미널을 클릭하면 입력을 재개할 수 있습니다. ⌘ + F 또는 Ctrl + F로 기존 검색어로 돌아갑니다. 검색창이나 대화상자가 열려 있으면 Esc로 해당 창을 닫습니다. Codex 질문은 **메인** 그룹의 터미널 탭에서 답변합니다.

## 데이터 이전과 동작 차이

첫 실행에서 기존 프로젝트, 작업·설정, Startup 대기 상태, 대화 ID를 읽습니다. Electron의 로컬 저장소는 임시 복사본으로 열고, 네이티브 기록은 `native-workspace-v1.json`과 `attachments/native-references`에 분리합니다. 기존 첨부 파일 본문과 Codex 대화는 공유하므로 원본을 삭제하면 참조할 수 없습니다.

- macOS 기본 경로는 `~/Library/Application Support/lite-ide`입니다.
- Windows 기본 경로는 `%APPDATA%\lite-ide`입니다.
- 독립된 테스트 환경은 `LITE_IDE_DATA_DIR`에 별도 폴더를 지정해 사용합니다.
- 창을 닫으면 로컬 터미널 연결이 종료됩니다. 재시작 시 저장한 Codex 대화 ID와 작업 경로를 확인합니다. 선택한 작업과 실행 중이거나 응답을 기다리는 작업은 바로 연결합니다. 나머지 작업 중 완료나 유휴 상태가 확인되면 **선택 시 연결**로 표시하고, 해당 작업을 열 때 터미널과 프록시를 실행합니다. 이미 열린 터미널은 다른 작업으로 이동해도 유지됩니다.
- 이전 버전에서 저장한 대화 ID를 Codex가 찾지 못하면 해당 Worktree에 메인 대화가 하나만 있을 때 자동 복구합니다. 여러 개라면 **대화 목록**에서 직접 선택해 주세요. 셸 명령이나 첫 요청을 자동으로 재전송하지 않습니다. 이전 초안은 **입력 가져오기**로 복원합니다.
- **YOLO 모드**로 Codex 대화를 시작하거나 재개합니다. 서브에이전트에 후속 지시를 보낼 때도 같은 권한을 요청합니다. 이 모드에서는 Codex가 별도의 승인이나 샌드박스 없이 명령을 실행할 수 있습니다. 신뢰할 수 있는 작업에서만 사용해 주세요. Codex 전역 설정은 변경하지 않습니다.
- 텍스트 미리보기는 1 MiB까지 지원합니다. 네이티브 창의 제목 표시줄과 egui 터미널을 사용하므로 기존 xterm과 일부 조작 방식이 다릅니다.
- **설정 → 일반 → 업데이트 확인 및 설치**로 새 버전을 확인합니다. 설치 파일의 SHA-256을 검사하고 macOS는 앱 ID, 버전과 서명도 검사합니다. 개발 실행에서는 앱을 교체하지 않습니다.
- **설정 → 일반 → Codex CLI 자동 업데이트**를 켜면 새 대화를 시작할 때 CLI 버전을 확인합니다. macOS에서 Homebrew로 설치한 Codex는 Homebrew 배포 버전과 비교하고, 그 외에는 npm 최신 안정 버전과 비교합니다. 업데이트에 실패하면 오류를 표시하고 기존 CLI로 시작합니다.
- [이전 Electron판](docs/electron.md)은 `npm ci` 후 `npm run start:electron`으로 실행할 수 있습니다.

## macOS 내장 두벌식 테스트

CMake가 설치된 Mac에서 `sh native/hangul-preview.sh`를 실행하면 지정된 커밋의 libhangul을 빌드해 `release/Lite IDE Hangul.app`에 포함합니다. 테스트 앱은 `~/Library/Application Support/lite-ide-hangul-preview`에 별도로 설정을 저장합니다. 시스템 입력 소스 설정은 그대로 유지됩니다.

macOS 두벌식을 선택한 뒤 첫 화면에서 `한글123`, `값이42` 등을 입력해 보세요. **설정 → 일반 → 한글 입력 방식**에서 내장 두벌식과 시스템 기본을 전환할 수 있습니다. 테스트 앱을 빌드한 뒤 `LITE_HANGUL_PREVIEW=1 npm test`와 `LITE_HANGUL_PREVIEW=1 npm run test:ui`로 검증합니다.

## 패키징

| 대상 | 빌드 명령 | 설치 파일 |
| --- | --- | --- |
| Windows x64 | `npm run package:win` | `release/Lite-IDE-0.22.0-win-x64.exe` |
| macOS Apple Silicon | `npm run package:mac -- arm64` | `release/Lite-IDE-0.22.0-mac-arm64.dmg` |

Windows 빌드는 MSVC와 NSIS를 사용합니다. 설치 폴더는 `%LOCALAPPDATA%\Programs\Lite IDE Native`이며 기존 Electron 설치 폴더를 유지합니다. macOS에서 Windows로 교차 빌드하려면 `mingw-w64`, `makensis`, Rust의 `x86_64-pc-windows-gnu` 대상이 필요합니다.

macOS 설치 파일은 Apple Silicon 전용입니다. 앱은 임시 서명을 사용합니다. 개발자 인증서 서명과 Apple 공증은 적용하지 않았습니다. DMG의 Lite IDE.app을 응용 프로그램 폴더로 복사하면 같은 이름의 앱과 교체될 수 있습니다.

[릴리스 워크플로](.github/workflows/release.yml)는 main 푸시 시 두 대상의 네이티브 테스트 및 패키징을 수행합니다. 두 빌드가 모두 성공하면 [GitHub Releases](https://github.com/jackrevol/lite-ide/releases)에 설치 파일과 SHA256SUMS.txt를 공개합니다. 버전은 package.json, package-lock.json, native/Cargo.toml, native/Cargo.lock을 함께 갱신하며 태그는 `v버전`입니다.

## 검증

`npm run test:ui`는 창을 숨긴 상태에서 실제 PTY로 한글 조합 직후 숫자·물음표·느낌표 입력, 응답이 지연되는 동안 문장 중간에 한글과 기호 삽입 및 좌우 이동, 검색·탭·창 전환 후 터미널 입력 복귀, 질문 응답 키의 순서, 설정·빠른 이동·새 작업·검색·변경 패널 단축키, 재연결 중 화면과 여러 저장소 탭, 긴 파일명의 탭 닫기와 복귀, 연속 출력 및 중단을 검사합니다. 실제 모델에 요청을 보내지 않습니다. `npm run test:codex`는 로그인한 Codex의 읽기 전용 조회와 프록시 인증을, `npm run test:browser`는 Chrome과 Playwright MCP 연결을 검사합니다. [네이티브 검증 안내](native/README.md)에 Rust 통합 검사와 자원 측정 절차가 있습니다.

기존 코드까지 검사하려면 `npm ci` 후 `npm run typecheck`, `npm test`, `npm run build`, `npm run test:ui`, `npm run test:ui -- --electron`을 실행합니다.
