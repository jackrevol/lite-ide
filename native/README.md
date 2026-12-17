# Lite IDE 네이티브 구현

기본 앱은 Rust 2024, egui, winit, OpenGL을 사용합니다. 지원 환경과 설치 파일 생성 방법은 [프로젝트 안내](../README.md)를 참고해 주세요.

- `src/main.rs`에서 창과 OpenGL 컨텍스트를 만들고 입력, PTY 출력, 예약된 갱신이 있을 때 화면을 다시 그립니다. 숨김 검증에서는 창을 표시하지 않으며 macOS 앱 활성화도 막습니다.
- `src/workspace.rs`와 `src/workspace/tasks.rs`에서 Worktree마다 터미널, 변경 파일 검색어, 선택한 저장소와 열린 탭을 관리합니다.
- `src/terminal.rs`는 portable-pty와 vt100으로 터미널을 실행하고 ANSI 출력과 한글 조합을 처리합니다.
- `src/workspace/changes.rs`에서 저장소 탭과 변경 트리를 그립니다. 선택한 저장소의 변경 사항은 기존 주기로 확인하고 다른 저장소의 개수는 첫 탐색과 수동 새로고침 때 백그라운드에서 순차 조회합니다. 상단 합계는 모든 개수가 확인된 경우에만 표시합니다.
- `src/workspace/deletion.rs`에서 추가 Worktree 삭제를 백그라운드로 처리합니다. 삭제 중인 경로가 재등록되지 않도록 하고, 작업 전용 PTY와 자식 프로세스를 종료합니다. 잠금 또는 경로 불일치가 확인되면 삭제를 중단하고 목록에 복원합니다.
- `src/git.rs`는 Git CLI의 Worktree 및 변경 목록을 읽습니다. 파일 미리보기에서 외부 diff 도구를 실행하지 않습니다.
- `src/codex.rs`는 로컬 Codex app-server 프록시를 통해 세션과 한도, 모델을 조회합니다. 터미널은 인증된 루프백 연결에서 대화별 첨부 및 브라우저 설정을 적용합니다. 첫 조회 후 한도와 모델을 60초 간격으로, 선택한 작업이 진행 중이거나 입력 대기 중이면 세션을 8초 간격으로 갱신합니다. 연결된 터미널은 Codex의 상태와 턴 이벤트를 받아 작업 목록과 탭에 반영합니다. 작업 폴더별로 부모 대화와 서브에이전트를 각각 최대 100건 조회합니다.
- `src/codex/browser.rs`는 초기화와 도구 목록 요청을 처리하고, 첫 도구 호출부터 세션별 Playwright를 실행합니다. `playwright-tools.json`은 `@playwright/mcp@0.0.85`의 기본 `tools/list` 응답 중 `result`입니다. 의존성 버전을 바꿀 때 이 파일도 갱신하고 `npm run test:browser`로 실제 도구 목록과 일치하는지 확인합니다.
- `src/codex/trust.rs`에서 원본 저장소가 이미 신뢰되었고 Git에 등록된 Worktree인지 확인합니다. 해당 터미널의 신뢰 조회에만 적용하며, 명시된 Worktree 설정이나 상위 폴더의 거부 기록을 덮어쓰지 않습니다.
- `src/terminal/copy.rs`는 터미널별로 최근 메인 대화 답변 본문을 최대 128 KiB까지 메모리에 보관합니다. 복사 시 화면 행의 앞뒤 문맥으로 원래 줄바꿈과 공백을 판별하며, 본문은 선택한 셀에서만 가져옵니다.
- `src/terminal/find.rs`는 터미널 버퍼의 셀 너비와 줄바꿈을 반영해 검색 결과 범위를 계산합니다.
- `src/storage.rs`는 기존 프로젝트 및 설정을 가져오고 네이티브 상태 파일을 임시 파일로 작성한 뒤 교체합니다. 상태 파일을 읽지 못하면 자동 저장을 중단합니다.
- `src/attachments.rs`는 작업별 첨부를 보관하고 `--attachment-mcp`로 해당 목록 안의 파일만 조회합니다. 파일을 반환하기 전에 경로와 SHA-256을 검사합니다.
- `src/jobs.rs`는 작업 초기화와 프로세스 조회 및 종료를 담당합니다. `src/desktop.rs`는 알림·음원·절전 제어·링크 열기를 처리합니다. 알림음 5종의 PCM 데이터는 기존 앱에서 생성한 샘플의 SHA-256과 비교합니다.
- `src/usage.rs`는 변경된 로컬 기록의 사용량만 다시 계산하고 `src/update.rs`는 설치 파일 검증 후 운영체제별 설치 도우미를 준비합니다.
- `src/workspace/input.rs`는 egui가 방향키와 Tab으로 포커스를 바꾸기 전에 터미널로 키를 전달합니다. 대화상자, 팝업, 텍스트 입력 필드가 열려 있으면 해당 UI에서 처리합니다.
- `src/workspace/chrome.rs`, `sidebar.rs`, `sessions.rs`에서 제목 표시줄, 프로젝트 목록과 메인·서브·파일 탭을 그립니다.

## 검증

```sh
cargo fmt --manifest-path native/Cargo.toml --check
cargo clippy --manifest-path native/Cargo.toml --release --locked --all-targets -- -D warnings
cargo test --manifest-path native/Cargo.toml --release --locked
# 아래 통합 검사는 기존 Electron 데이터, 로그인한 Codex, Chrome, Playwright MCP 및 패키징한 DMG가 있는 macOS 개발 환경에서 실행합니다.
cargo test --manifest-path native/Cargo.toml --release --locked -- --include-ignored
```

macOS 비교는 Electron 프로젝트 의존성을 설치한 뒤 저장소 루트에서 실행합니다.

```sh
npm ci
npm run test:ui
LITE_NATIVE_COMPACT=1 LITE_NATIVE_LIGHT=1 npm run test:ui
npm run test:ui -- --compare-native --smoke
npm run test:ui -- --compare-native
```

두 앱은 창을 표시하지 않고 동일한 임시 Worktree와 `scripts/fixtures/codex-terminal.mjs`를 사용합니다. 네이티브 창에만 한글 조합 확정과 파일 탭 클릭 이벤트를 넣어 출력이 유지되는지 확인합니다. 두 앱에 초당 약 10줄의 출력을 보내고 Ctrl+C로 멈춥니다. 비교 중 실제 모델에 요청을 보내지 않습니다.

- `--smoke`는 짧게 실행하며 네이티브 화면을 `artifacts/native.png`로 저장합니다.
- 기본 비교는 캡처를 생략합니다. 대기 10초와 연속 출력 6초 예열 후 15초를 측정해 `artifacts/native-comparison.json`에 기록합니다. `LITE_NATIVE_BINARY`에 번들 안의 실행 파일 경로를 지정할 수 있습니다.
- CPU는 프로세스 누적 CPU 시간의 변화량을 경과 시간으로 나눕니다. 논리 코어 하나가 100%입니다. 메모리는 1초 간격으로 수집한 앱 프로세스 RSS 합계의 평균입니다. 공유 메모리는 중복 집계될 수 있습니다. 외부 터미널 자식 프로세스와 테스트 도구는 제외합니다.
- 두 앱 모두 테스트용 Codex 응답을 사용합니다. 네이티브 앱에는 한도와 세션을 고정된 값으로 표시합니다. 터미널 출력에 따른 렌더링 부하를 비교하며 실제 모델 실행, 여러 작업의 동시 실행, 브라우저 도구 사용 시 리소스 소비는 포함하지 않습니다.

## 0.19.4 Apple Silicon 메모리 측정

2026년 12월 15일, 같은 Mac에서 0.19.3 배포본과 0.19.4 로컬 패키지를 각각 `LITE_NATIVE_BINARY`로 지정했습니다. 위 비교 테스트의 1320×850 숨김 창과 모의 터미널 1개를 사용했습니다. 아래 수치는 macOS `proc_pid_rusage`의 `ri_phys_footprint`를 네이티브 앱 본체 PID에서 약 250ms 간격으로 측정한 평균입니다. 기존 RSS 벤치마크와는 집계 방식이 다릅니다. 외부 Codex 프로세스와 실제 다중 세션은 제외했습니다.

| 구간 | 0.19.3 | 0.19.4 |
| --- | ---: | ---: |
| 대기 | 189.0 MiB | 136.9 MiB |
| 연속 출력 | 239.2 MiB | 186.7 MiB |

`src/workspace/fonts.rs`에서 macOS 시스템 글꼴을 읽기 전용으로 매핑하고 다른 플랫폼에서도 동일한 바이트를 공유합니다. OpenGL에는 색상 버퍼만 요청합니다. Codex 연결 시 대용량 메시지에서 발생하는 일시적인 복사 비용은 이 화면 벤치마크에 포함되지 않습니다.

## 0.19.0 Apple Silicon 측정 결과

2026년 12월 15일, macOS에서 같은 소스 트리의 기존 Electron 앱과 네이티브 앱을 1320×850 숨김 창으로 한 번씩 측정했습니다. 한글 입력은 조합 확정 이벤트를 주입했습니다.

| 구간 | Electron CPU | 네이티브 CPU | Electron RSS | 네이티브 RSS |
| --- | ---: | ---: | ---: | ---: |
| 대기 10.14초 | 0.10% | 0.00% | 529.5 MiB | 99.4 MiB |
| 연속 출력 15.22초 | 10.84% | 3.09% | 554.4 MiB | 99.8 MiB |

연속 출력 구간에서 네이티브 앱의 CPU 사용률은 71.5%, RSS는 82.0% 낮았습니다. 대기 구간의 0.00%는 측정값을 소수 둘째 자리로 반올림한 수치입니다.
