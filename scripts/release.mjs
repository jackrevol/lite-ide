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

- Windows x64: .exe 설치 파일
- macOS Apple Silicon: arm64.dmg
- 파일 무결성: SHA256SUMS.txt

Git과 Codex CLI가 필요합니다. 현재 배포 파일은 개발자 인증서 서명 및 Apple 공증을 적용하지 않았습니다.

## macOS 첫 설치

1. Apple Silicon용 DMG를 열고 Lite IDE.app을 쓰기 가능한 응용 프로그램(Applications) 폴더로 복사한 뒤 DMG를 추출합니다.
2. 복사한 앱을 실행하고 Apple이 악성 코드 여부를 확인할 수 없다는 경고가 나오면 닫습니다.
3. 이 저장소에서 받은 앱인지 확인한 뒤 **시스템 설정 → 개인정보 보호 및 보안 → 그래도 열기**에서 Lite IDE 실행을 허용합니다.

자세한 절차: [Apple의 앱 실행 허용 안내](https://support.apple.com/ko-kr/102445)

## 네이티브 화면과 키보드 조작

프로젝트 목록, 메인·서브·파일 탭, 하단 파일 첨부와 프로세스 영역을 기존 배치로 복원했습니다. 터미널에서 질문에 답할 때 Tab과 방향키가 다른 버튼으로 이동하던 문제를 수정했습니다. 설정, 빠른 이동, 새 작업, 검색, 변경 사항 표시 단축키는 저장소 README에서 확인할 수 있습니다. 브라우저 도구를 사용하려면 Node.js와 npm이 필요합니다. 이후 업데이트는 환경 설정에서 확인할 수 있습니다.

작업 상태 아이콘과 기존 알림음 5종을 복원했습니다. Codex 한도는 백그라운드에서 갱신하며 사용 내역은 기간별로 확인할 수 있습니다. 터미널이 열린 작업도 삭제 확인 후 정리할 수 있습니다. 연결이 끊긴 작업은 폴더를 보존하고 로컬 기록만 지웁니다.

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
