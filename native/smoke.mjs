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
      resolve('artifacts/native.png'),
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
      '한글 입력, 변경 파일 열기, 탭 복귀, 연속 출력과 중단 검증 통과 · ' + packets + '개 패킷',
    )
  } finally {
    clearTimeout(timeout)
    clearTimeout(stop)
    lines.close()
  }
} finally {
  rmSync(repo, { recursive: true, force: true, maxRetries: 3 })
}
