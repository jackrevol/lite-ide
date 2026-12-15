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

## 변경 사항 패널 개선

저장소가 여러 개일 때 탭과 전체 저장소 메뉴에 변경 파일 수를 표시하고, 선택한 저장소의 브랜치를 보여 줍니다. 저장소별로 파일 검색어와 폴더 접힘 상태를 유지합니다. 긴 파일명과 확장자, 선택 표시, 마우스를 올렸을 때 잘리던 테두리를 다듬었습니다. 파일 목록은 화면에 보이는 행만 그리고 새 파일 미리보기는 실제 내용부터 표시합니다.

## IDE 메모리 사용량 개선

시스템 글꼴을 중복 복사하지 않도록 하고, 2D 화면을 그릴 때 사용하지 않는 깊이 및 스텐실 버퍼를 제외했습니다. 긴 Codex 대화를 다시 연결할 때 상태를 확인하는 데 필요한 필드만 읽고 대용량 응답의 전송 버퍼를 세션마다 보관하지 않도록 변경했습니다. 해상도와 터미널 기록 보관 범위는 그대로 유지했습니다.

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
