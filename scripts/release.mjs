import { appendFile, readFile, writeFile } from 'node:fs/promises'
import { prepareInstallers } from './release-assets.mjs'
import { execFileSync } from 'node:child_process'
import { join } from 'node:path'

const command = process.argv[2]
if (command === 'metadata') {
  const pkg = JSON.parse(await readFile('package.json', 'utf8'))
  const version = pkg.version
  if (typeof version !== 'string' || !/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(version))
    throw new Error('package.json 버전은 0.2.0과 같은 정식 버전 형식이어야 합니다.')
  const output = `version=${version}\ntag=v${version}\n`
  if (process.env.GITHUB_OUTPUT)
    await appendFile(process.env.GITHUB_OUTPUT, output, 'utf8')
  console.log(output.trim())
} else if (command === 'publish') {
  const version = process.env.RELEASE_VERSION
  const sha = process.env.GITHUB_SHA
  const repo = process.env.GH_REPO
  if (
    !/^\d+\.\d+\.\d+$/.test(version ?? '') ||
    !/^[a-f0-9]{40}$/.test(sha ?? '') ||
    !repo
  )
    throw new Error('릴리스 환경 변수가 올바르지 않습니다.')
  const gh = (...args) =>
    execFileSync('gh', args, {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    }).trim()
  const tag = `v${version}`
  const directory = 'release-assets'
  const names = await prepareInstallers(directory, version)
  const notes = `main 커밋 ${sha}에서 자동 빌드했습니다.

## 변경 사항 트리 통합

- 변경 파일과 Git이 무시하는 파일·폴더를 하나의 트리에서 확인할 수 있습니다. 무시된 항목은 청회색과 !! 표시로 구분하며 변경 건수에서 제외합니다.
- 모든 폴더는 처음에 접혀 있습니다. 무시된 폴더는 펼칠 때 내용을 읽으며, 상단 검색창에서 변경 파일과 함께 검색할 수 있습니다.

## 터미널 파일 링크와 HTML 열기

- 작업 폴더 안에서 Git이 무시하는 파일과 폴더도 터미널 경로를 클릭해 열 수 있습니다. 폴더는 Finder나 파일 탐색기에서, .env.local 같은 설정 파일은 텍스트 편집기에서 엽니다. 알 수 없는 파일 형식은 폴더에서 위치를 표시합니다.
- 터미널 링크와 변경 사항 패널의 **기본 앱으로 열기**에서 HTML 파일(.html, .htm)을 운영체제에 연결된 앱으로 엽니다.

## 실행 권한 안내

- **새 대화와 기존 대화 재개 시 YOLO 모드를 적용합니다.** 서브에이전트에 후속 지시를 보낼 때도 같은 권한을 요청합니다. Codex가 별도 승인이나 샌드박스 없이 명령을 실행할 수 있으므로 신뢰할 수 있는 작업에서만 사용해 주세요. Codex 전역 설정은 변경하지 않습니다.

## 설치 파일

- Windows x64용 .exe
- macOS Apple Silicon용 .dmg
- 파일 무결성 확인용 SHA256SUMS.txt

Git과 Codex CLI가 필요합니다. 현재 배포 파일은 개발자 인증서 서명 및 Apple 공증을 적용하지 않았습니다.

## macOS 첫 설치

1. Apple Silicon용 DMG를 열고 Lite IDE.app을 쓰기 가능한 응용 프로그램(Applications) 폴더로 복사한 뒤 DMG를 추출합니다.
2. 복사한 앱을 실행하고 Apple이 악성 코드 여부를 확인할 수 없다는 경고가 나오면 닫습니다.
3. 이 저장소에서 받은 앱인지 확인한 뒤 **시스템 설정 → 개인정보 보호 및 보안 → 그래도 열기**에서 Lite IDE 실행을 허용합니다.

자세한 절차는 [Apple의 앱 실행 허용 안내](https://support.apple.com/ko-kr/102445)를 참고해 주세요.

## 작업 삭제 시 주의 사항

**작업 삭제를 누르면 별도 확인 없이 삭제가 시작됩니다.** 해당 작업의 Codex·셸 터미널과 그 하위 프로세스를 강제 종료하고 시작 스크립트를 중단한 뒤, 미커밋 변경과 미추적·무시 파일을 포함한 추가 Worktree, 전용 로컬 브랜치와 IDE 작업 기록을 백그라운드에서 삭제합니다. 원격 브랜치와 Codex 원본 대화는 보존합니다.

`
  await writeFile(join(directory, 'release-notes.md'), notes, 'utf8')
  // 재실행 시 공개된 릴리스는 변경하지 않고, 업로드가 중단된 경우만 이어서 처리합니다.
  let release
  try {
    const existing = JSON.parse(
      gh('release', 'view', tag, '--json', 'databaseId,isDraft,url'),
    )
    release = {
      id: existing.databaseId,
      draft: existing.isDraft,
      html_url: existing.url,
    }
  } catch (error) {
    if (
      !/release not found|HTTP 404/i.test(String(error.stderr ?? error.message))
    )
      throw error
  }
  if (release && !release.draft) {
    console.log(`이미 공개된 릴리스: ${release.html_url}`)
  } else {
    if (!release) {
      // 생성 응답의 ID를 바로 사용해 목록 API의 반영 지연에 의존하지 않습니다.
      release = JSON.parse(
        execFileSync(
          'gh',
          ['api', '--method', 'POST', `repos/${repo}/releases`, '--input', '-'],
          {
            encoding: 'utf8',
            input: JSON.stringify({
              tag_name: tag,
              target_commitish: sha,
              name: `Lite IDE ${version}`,
              body: notes,
              generate_release_notes: true,
              draft: true,
            }),
            stdio: ['pipe', 'pipe', 'pipe'],
          },
        ),
      )
    }
    gh(
      'release',
      'upload',
      tag,
      ...[...names, 'SHA256SUMS.txt'].map((name) => join(directory, name)),
      '--clobber',
    )
    // 완료 순서가 달라도 버전이 가장 높은 릴리스를 Latest로 선택합니다.
    const published = JSON.parse(
      gh(
        'api',
        '--method',
        'PATCH',
        `repos/${repo}/releases/${release.id}`,
        '-F',
        'draft=false',
        '-f',
        'make_latest=legacy',
      ),
    )
    console.log(`릴리스 공개 완료: ${published.html_url}`)
  }
} else {
  throw new Error('사용법: node scripts/release.mjs metadata|publish')
}
