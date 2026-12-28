import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { once } from 'node:events'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { createInterface } from 'node:readline'

const repo = mkdtempSync(join(tmpdir(), 'lite-native-ui-'))
try {
  execFileSync('git', ['-C', repo, 'init', '-b', 'main'], { windowsHide: true })
  writeFileSync(join(repo, '터미널 테스트.txt'), '한글 입력 확인\n')
  writeFileSync(join(repo, '한글로 된 긴 파일 이름과 닫기 버튼 테스트.txt'), '추가된 내용입니다.\n두 번째 줄입니다.\n')
  mkdirSync(join(repo, '화면', 'src'), { recursive: true })
  writeFileSync(join(repo, '화면', 'src', 'index.ts'), 'export {}\n')
  writeFileSync(join(repo, '화면', 'README.md'), '# 문서\n')
  mkdirSync(join(repo, '.git', 'info'), { recursive: true })
  writeFileSync(join(repo, '.git', 'info', 'exclude'), 'build/\n.env.local\n*.log\n')
  mkdirSync(join(repo, 'build'))
  writeFileSync(join(repo, 'build', '테스트 결과.txt'), '빌드 성공\n')
  writeFileSync(join(repo, '.env.local'), 'MODE=test\n')
  writeFileSync(join(repo, '로컬 개발 서버 실행 기록.log'), 'ready\n')
  mkdirSync('artifacts', { recursive: true })
  const binary = process.env.LITE_NATIVE_BINARY || process.argv[2]
  const reply = execFileSync(binary, ['--attachment-mcp', join(repo, 'references.json')], {
    input: JSON.stringify({ id: 1, method: 'tools/list' }) + '\n',
    windowsHide: true,
    timeout: 10000,
  })
  assert.equal(JSON.parse(reply).result.tools[0].name, 'resolve_attachment')
  const child = spawn(
    binary,
    [
      '--benchmark',
      repo,
      process.execPath,
      resolve('scripts/fixtures/codex-terminal.mjs'),
      resolve(process.env.LITE_NATIVE_COMPACT ? 'artifacts/native-compact.png' : 'artifacts/native.png'),
    ],
    {
      stdio: ['pipe', 'pipe', 'inherit'],
      windowsHide: true,
      env: { ...process.env, LITE_NATIVE_UI_FIXTURE: '1' },
    },
  )
  let packets = 0
  let stop
  const timeout = setTimeout(() => child.kill(), 30000)
  const lines = createInterface({ input: child.stdout })
  lines.on('line', (line) => {
    if (line.startsWith('READY ') && !stop) {
      child.stdin.write('start\n')
      stop = setTimeout(() => child.stdin.write('stop\n'), 1500)
    }
    if (line.startsWith('DONE ')) packets = Number(line.split(' ')[1])
  })
  try {
    const [code, signal] = await once(child, 'close')
    assert.equal(code, 0, '숨김 창 테스트 실패 ' + (signal || code))
    assert.ok(packets >= 5, 'PTY 연속 출력을 확인하지 못했습니다.')
    console.log(
      '한글 조합 직후 숫자 입력, 탭·창 전환 시 한글 마지막 글자 유지, 검색·메뉴·탭·창 전환 후 터미널 한영 입력 복귀, 질문 응답 키·Tab·Shift+Tab·Esc·숫자·공백·줄바꿈, 설정·새 작업·검색·빠른 이동·변경 패널 단축키, 재연결 화면, 사용량 상세·기간별 내역, 서브레포 탭과 전체 목록 드래그 정렬, 변경 트리의 무시 폴더 기본 접힘·펼치기·파일 미리보기·다시 접기, 복수 파일 탭 열기와 닫기, 탭 복귀, 연속 출력과 중단 검증 통과 · ' + packets + '개 패킷',
    )
  } finally {
    clearTimeout(timeout)
    clearTimeout(stop)
    lines.close()
  }
} finally {
  rmSync(repo, { recursive: true, force: true, maxRetries: 3 })
}
