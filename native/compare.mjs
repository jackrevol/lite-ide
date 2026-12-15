import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

// 앱의 CPU 누적 시간과 RSS만 비교합니다. 양쪽의 외부 PTY 자식은 제외합니다.
function sample(pids) {
  const lines = execFileSync('ps', ['-p', pids.join(','), '-o', 'time=,rss='], { encoding: 'utf8' })
    .trim()
    .split('\n')
  assert.equal(lines.length, pids.length)
  let cpu = 0,
    rss = 0
  for (const line of lines) {
    const [time, memory] = line.trim().split(/\s+/)
    cpu += time.split(':').reduce((value, part) => value * 60 + Number(part), 0)
    rss += Number(memory) / 1024
  }
  return { cpu, rss }
}

export async function compareNative({ app, page, task, snapshot, command, waitScreen, until }) {
  assert.equal(process.platform, 'darwin', '이 비교 스크립트는 macOS ps 기준입니다.')
  const quick = process.argv.includes('--smoke')
  await writeFile(join(task.path, '터미널 테스트.txt'), '한글 입력과 탭 복귀 확인\n')
  const electron = await app.evaluate(({ BrowserWindow, app }) => {
    const win = BrowserWindow.getAllWindows()[0]
    win.setContentSize(1320, 850)
    win.webContents.setBackgroundThrottling(false)
    return { visible: win.isVisible(), pids: app.getAppMetrics().map((m) => m.pid) }
  })
  assert.equal(electron.visible, false)
  await page.getByRole('button', { name: '변경 사항 새로고침', exact: true }).click()
  await page.getByRole('treeitem', { name: '터미널 테스트.txt', exact: true }).waitFor()
  await waitScreen('codex>')
  const binary = process.env.LITE_NATIVE_BINARY || resolve('native/target/release/lite-ide-native')
  const child = spawn(
    binary,
    [
      '--benchmark',
      task.path,
      process.execPath,
      resolve('scripts/fixtures/codex-terminal.mjs'),
      ...(quick ? [resolve('artifacts/native.png')] : []),
    ],
    { stdio: ['pipe', 'pipe', 'inherit'], env: { ...process.env, LITE_NATIVE_UI_FIXTURE: '1' } },
  )
  const exit = once(child, 'exit')
  let output = ''
  child.stdout.on('data', (chunk) => {
    output += chunk
    process.stdout.write(chunk)
  })
  try {
    await until(() => {
      assert.equal(child.exitCode, null, '네이티브 앱이 조기 종료되었습니다.')
      return output.includes('READY')
    }, '네이티브 한글 입력과 변경 파일 탭 복귀')
    const measure = async (phase, seconds) => {
      const read = () => ({ electron: sample(electron.pids), native: sample([child.pid]) })
      const first = read(),
        start = performance.now()
      const samples = []
      for (let i = 0; i < seconds; i++) {
        await delay(1000)
        samples.push(read())
      }
      const elapsed = (performance.now() - start) / 1000
      const stats = { phase, seconds: elapsed.toFixed(2) }
      for (const name of Object.keys(first)) {
        const rss = samples.reduce((sum, row) => sum + row[name].rss, 0) / samples.length
        const cpu = ((samples.at(-1)[name].cpu - first[name].cpu) * 100) / elapsed
        stats[name] = { cpu: +cpu.toFixed(2), rssMiB: +rss.toFixed(1) }
      }
      console.log(JSON.stringify(stats))
      return stats
    }
    await delay(1000)
    const idle = await measure('idle', quick ? 1 : 10)
    child.stdin.write('start\n')
    await command('/slow')
    await waitScreen('working')
    await delay(quick ? 300 : 6000)
    const before = (await snapshot(task.id)).sequence
    const stream = await measure('stream', quick ? 1 : 15)
    const count = (await snapshot(task.id)).sequence - before
    await page.keyboard.press('Control+c')
    child.stdin.write('stop\n')
    await waitScreen('INTERRUPTED')
    await until(() => child.exitCode !== null, '네이티브 터미널 중단과 창 종료')
    assert.equal((await exit)[0], 0)
    const packets = Number(output.match(/DONE (\d+)/)?.[1])
    assert.ok(count >= (quick ? 5 : 120) && packets >= (quick ? 5 : 180))
    if (!quick)
      await writeFile(
        'artifacts/native-comparison.json',
        JSON.stringify({ idle, stream, count, packets }, null, 2),
      )
  } finally {
    if (child.exitCode === null) child.kill()
    await exit
  }
}
