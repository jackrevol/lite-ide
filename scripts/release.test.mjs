import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { prepareInstallers } from './release-assets.mjs'
import { fileURLToPath } from 'node:url'

const script = fileURLToPath(new URL('./release.mjs', import.meta.url))
test('배포는 package.json 버전을 그대로 사용하고 실행 번호나 재실행으로 변경하지 않는다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-release-version-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  await writeFile(join(directory, 'package.json'), JSON.stringify({ version: '0.2.0' }))
  for (const run of ['1', '49', '']) {
    const output = join(directory, `output-${run}`)
    execFileSync(process.execPath, [script, 'metadata'], {
      cwd: directory,
      env: { ...process.env, GITHUB_RUN_NUMBER: run, GITHUB_OUTPUT: output },
    })
    assert.equal(await readFile(output, 'utf8'), 'version=0.2.0\ntag=v0.2.0\n')
  }
  for (const version of ['v0.2.0', '0.2.0-beta', '0.2.0\ntag=wrong', '01.2.0', 2, null]) {
    await writeFile(join(directory, 'package.json'), JSON.stringify({ version }))
    const result = spawnSync(process.execPath, [script, 'metadata'], {
      cwd: directory, encoding: 'utf8',
      env: { ...process.env, GITHUB_RUN_NUMBER: '49', GITHUB_OUTPUT: '' },
    })
    assert.notEqual(result.status, 0)
    assert.match(result.stderr, /package.json 버전/)
  }
})

test('Windows x64와 Apple Silicon 설치 파일만으로 릴리스 체크섬을 만든다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-release-assets-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const win = 'Lite-IDE-0.19.0-win-x64.exe'
  const mac = 'Lite-IDE-0.19.0-mac-arm64.dmg'
  await writeFile(join(directory, win), 'win')
  await assert.rejects(prepareInstallers(directory, '0.19.0'), /설치 파일 두 개/)
  await writeFile(join(directory, mac), 'mac')
  assert.deepEqual(await prepareInstallers(directory, '0.19.0'), [win, mac])
  const sums = await readFile(join(directory, 'SHA256SUMS.txt'), 'utf8')
  const lines = sums.trim().split('\n')
  assert.deepEqual(lines.map((line) => line.slice(66)), [win, mac])
  for (const line of lines) assert.match(line, /^[a-f0-9]{64}  /)
})
