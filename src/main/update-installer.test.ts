import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createHash } from 'node:crypto'
import { spawn, execFile } from 'node:child_process'
import {
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  rm,
  writeFile,
} from 'node:fs/promises'
import { join } from 'node:path'
import { tmpdir } from 'node:os'
import { promisify } from 'node:util'
import { setTimeout as delay } from 'node:timers/promises'
import { once } from 'node:events'
import {
  installAfterExit,
  installErrorFile,
  installErrorHistoryFile,
  takeInstallError,
  startMacInstallWorker,
} from './update-installer.ts'

const run = promisify(execFile)
async function waitForFile(path: string) {
  for (let i = 0; i < 300; i++) {
    const text = await readFile(path, 'utf8').catch(() => '')
    if (text) return text
    await delay(50)
  }
  throw new Error(`설치 도우미 결과 대기 시간 초과: ${path}`)
}
function parent() {
  return spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], {
    windowsHide: true,
    stdio: 'ignore',
  })
}

test(
  'Windows 설치 도우미는 앱 종료 후에만 silent 설치와 재실행 옵션을 전달한다',
  { skip: process.platform !== 'win32' },
  async (t) => {
    const directory = await mkdtemp(join(tmpdir(), 'lite-installer-'))
    t.after(() =>
      rm(directory, {
        recursive: true,
        force: true,
        maxRetries: 10,
        retryDelay: 100,
      }),
    )
    const installer = join(directory, '한글 installer.exe')
    const source = join(directory, 'compile.ps1')
    await writeFile(
      source,
      String.raw`param([string]$Destination)
Add-Type -OutputAssembly $Destination -OutputType ConsoleApplication -TypeDefinition @'
using System;
using System.IO;
using System.Reflection;
public class Fixture {
  public static void Main(string[] args) {
    string directory = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);
    if (args.Length > 0 && args[0] == "hold") {
      File.WriteAllText(Path.Combine(directory, "holder-ready.txt"), "ready");
      DateTime deadline = DateTime.UtcNow.AddSeconds(20);
      while (!File.Exists(Path.Combine(directory, "holder-release.txt")) && DateTime.UtcNow < deadline) System.Threading.Thread.Sleep(50);
      return;
    }
    if (args.Length > 0 && args[0].EndsWith("attachment-mcp.cjs")) {
      File.WriteAllText(Path.Combine(directory, "helper-ready.txt"), "ready");
      System.Threading.Thread.Sleep(20000);
      return;
    }
    if (File.Exists(Path.Combine(directory, "fail.flag"))) Environment.Exit(2);
    File.WriteAllText(Path.Combine(directory, "installed.txt"), String.Join(" ", args));
    File.WriteAllText(Path.Combine(directory, "installer-cwd.txt"), Environment.CurrentDirectory);
  }
}
'@
`,
      'utf8',
    )
    await run(
      'powershell.exe',
      [
        '-NoProfile',
        '-NonInteractive',
        '-ExecutionPolicy',
        'Bypass',
        '-File',
        source,
        installer,
      ],
      { windowsHide: true },
    )
    const sha256 = createHash('sha256')
      .update(await readFile(installer))
      .digest('hex')
    for (const tamper of [false, true]) {
      const cache = join(directory, tamper ? 'tamper-cache' : 'cache')
      const app = parent()
      try {
        await installAfterExit({
          platform: 'win32',
          installer,
          sha256,
          executable: join(directory, 'not-installed.exe'),
          cacheDirectory: cache,
          version: '0.2.0',
          parentPid: app.pid!,
        })
        if (!tamper)
          assert.equal(
            await readFile(join(directory, 'installed.txt'), 'utf8').catch(
              () => '',
            ),
            '',
          )
        if (tamper) await writeFile(installer, 'tampered', 'utf8')
        app.kill()
        if (tamper)
          assert.match(
            await waitForFile(join(cache, installErrorFile)),
            /checksum/,
          )
        else
          assert.equal(
            await waitForFile(join(directory, 'installed.txt')).catch(
              async (error) => {
                throw new Error(
                  await readFile(join(cache, installErrorFile), 'utf8').catch(
                    () => String(error),
                  ),
                )
              },
            ),
            '/S --force-run',
          )
        await delay(300)
        if (!tamper) {
          assert.equal(await readFile(join(directory, 'installer-cwd.txt'), 'utf8'), directory)
          await rm(join(directory, 'installed.txt'))
          const driver = join(directory, 'driver.mjs')
          await writeFile(
            driver,
            `import { installAfterExit } from ${JSON.stringify(new URL('./update-installer.ts', import.meta.url).href)};\nawait installAfterExit(${JSON.stringify({ platform: 'win32', installer, sha256, executable: join(directory, 'not-installed.exe'), cacheDirectory: join(directory, 'exit-cache'), version: '0.2.0' })});\n`,
            'utf8',
          )
          await run(process.execPath, ['--experimental-strip-types', driver], {
            windowsHide: true,
            timeout: 20000,
          })
          assert.equal(
            await waitForFile(join(directory, 'installed.txt')),
            '/S --force-run',
          )
          await delay(300)
          await rm(join(directory, 'installed.txt'))

          // 메인이 먼저 끝나도 같은 앱 실행 파일을 사용하는 프로세스가 남으면 기다립니다.
          const helperScript = join(directory, '한글 helper', 'attachment-mcp.cjs')
          const holder = spawn(installer, ['hold', helperScript], { windowsHide: true, stdio: 'ignore' })
          const holderExit = once(holder, 'exit')
          const delayedApp = parent()
          try {
            await waitForFile(join(directory, 'holder-ready.txt'))
            await installAfterExit({
              platform: 'win32', installer, sha256, executable: installer,
              cacheDirectory: join(directory, 'remaining-process-cache'), version: '0.2.0', parentPid: delayedApp.pid!,
              helperScripts: [helperScript, join(directory, 'browser-helper.cjs')],
            })
            delayedApp.kill()
            await delay(500)
            assert.equal(await readFile(join(directory, 'installed.txt'), 'utf8').catch(() => ''), '')
            await writeFile(join(directory, 'holder-release.txt'), 'release', 'utf8')
            await holderExit
            assert.equal(await waitForFile(join(directory, 'installed.txt')), '/S --force-run')
          } finally {
            holder.kill()
            delayedApp.kill()
            await holderExit
          }
          await delay(300)
          await rm(join(directory, 'installed.txt'))

          // daemon에서 따로 실행한 앱 MCP는 정확한 실행 파일과 첫 스크립트 인수로만 식별합니다.
          const helper = spawn(installer, [helperScript], { windowsHide: true, stdio: 'ignore' })
          const helperExit = once(helper, 'exit')
          const helperApp = parent()
          const helperCache = join(directory, 'helper-cache')
          try {
            await waitForFile(join(directory, 'helper-ready.txt'))
            await installAfterExit({
              platform: 'win32', installer, sha256, executable: installer,
              helperScripts: [helperScript, join(directory, 'browser-helper.cjs')],
              cacheDirectory: helperCache, version: '0.2.0', parentPid: helperApp.pid!,
            })
            helperApp.kill()
            await helperExit
            assert.equal(await waitForFile(join(directory, 'installed.txt')), '/S --force-run')
            const worker = (await readdir(helperCache)).find((name) => name.startsWith('install-'))!
            assert.match(await readFile(join(helperCache, worker, 'install.log'), 'utf8'), /Stopping app helper process/)
          } finally {
            helper.kill()
            helperApp.kill()
            await helperExit
          }
          await delay(300)
          await rm(join(directory, 'installed.txt'))

          const failedApp = parent()
          const failedCache = join(directory, 'failed-cache')
          try {
            await writeFile(join(directory, 'fail.flag'), 'fail', 'utf8')
            await installAfterExit({
              platform: 'win32', installer, sha256, executable: join(directory, 'not-installed.exe'),
              cacheDirectory: failedCache, version: '0.2.0', parentPid: failedApp.pid!,
            })
            failedApp.kill()
            const failure = await waitForFile(join(failedCache, installErrorFile))
            assert.match(failure, /Installer exited with code 2/)
            const logPath = failure.split('Log: ')[1].trim()
            assert.match(await readFile(logPath, 'utf8'), /Starting installer\.[\s\S]*Installer exited with code 2/)
            assert.match(await takeInstallError(failedCache), /이전 앱 파일을 교체하지 못해/)
            assert.match(await readFile(join(failedCache, installErrorHistoryFile), 'utf8'), /Installer exited with code 2/)
            assert.equal(await takeInstallError(failedCache), '')
          } finally {
            failedApp.kill()
            await rm(join(directory, 'fail.flag'), { force: true })
          }
        }
      } finally {
        app.kill()
      }
    }
  },
)

test('표시한 설치 오류는 이력에 보관하고 중복 표시하지 않는다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-installer-history-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const original = 'Installer checksum changed after download.'
  await writeFile(join(directory, installErrorFile), original, 'utf8')
  assert.equal(await takeInstallError(directory), original)
  assert.equal(await takeInstallError(directory), '')
  assert.match(await readFile(join(directory, installErrorHistoryFile), 'utf8'), /checksum changed/)
  await writeFile(join(directory, installErrorHistoryFile), 'x'.repeat(65536), 'utf8')
  await writeFile(join(directory, installErrorFile), 'second failure', 'utf8')
  assert.equal(await takeInstallError(directory), 'second failure')
  const history = await readFile(join(directory, installErrorHistoryFile), 'utf8')
  assert.ok(history.length <= 65536)
  assert.match(history, /second failure/)
})

test(
  'macOS 설치 도우미는 검증된 업데이트의 격리만 해제하고 변조된 앱은 교체하지 않는다',
  { skip: process.platform !== 'darwin' },
  async (t) => {
    const root = await mkdtemp(join(tmpdir(), 'lite-installer-'))
    t.after(() => rm(root, { recursive: true, force: true }))
    const target = join(root, '한글 Lite IDE.app')
    const quarantine = '0081;00000000;LiteIDEUpdateTest;'
    const unrelated = join(root, '다른 다운로드.txt')
    await writeFile(unrelated, 'unrelated', 'utf8')
    await run('/usr/bin/xattr', ['-w', 'com.apple.quarantine', quarantine, unrelated])
    for (const { tamper, quarantined } of [
      { tamper: false, quarantined: false },
      { tamper: false, quarantined: true },
      { tamper: true, quarantined: true },
    ]) {
      await mkdir(join(target, 'Contents', 'Resources'), { recursive: true })
      await writeFile(
        join(target, 'Contents', 'Resources', 'marker'),
        'old',
        'utf8',
      )
      const staging = await mkdtemp(join(root, '.lite-ide-update-'))
      const staged = join(staging, 'Lite IDE.app')
      await mkdir(join(staged, 'Contents', 'MacOS'), { recursive: true })
      await copyFile('/usr/bin/true', join(staged, 'Contents', 'MacOS', 'test'))
      await writeFile(
        join(staged, 'Contents', 'Info.plist'),
        '<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>dev.jackrevol.liteide</string><key>CFBundleExecutable</key><string>test</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>',
        'utf8',
      )
      await mkdir(join(staged, 'Contents', 'Resources'), { recursive: true })
      await writeFile(
        join(staged, 'Contents', 'Resources', 'marker'),
        'new',
        'utf8',
      )
      await run('/usr/bin/codesign', ['--force', '--sign', '-', staged])
      await run('/usr/bin/xattr', ['-w', 'dev.liteide.test', 'preserved', staged])
      if (quarantined) {
        // 앱 루트뿐 아니라 내부 파일에 남은 다운로드 격리도 처리해야 합니다.
        await run('/usr/bin/xattr', ['-w', '-r', 'com.apple.quarantine', quarantine, staged])
      }
      if (tamper)
        await writeFile(
          join(staged, 'Contents', 'Resources', 'marker'),
          'tampered',
          'utf8',
        )
      const directory = await mkdtemp(join(root, 'worker-'))
      const app = parent()
      try {
        await startMacInstallWorker({
          staging,
          target,
          directory,
          parentPid: app.pid!,
          relaunch: false,
        })
        assert.equal(
          await readFile(
            join(target, 'Contents', 'Resources', 'marker'),
            'utf8',
          ),
          'old',
        )
        app.kill()
        if (tamper) {
          await waitForFile(join(root, installErrorFile))
          assert.equal(
            (await run('/usr/bin/xattr', ['-p', 'com.apple.quarantine', staged])).stdout.trim(),
            quarantine,
            '서명 검증에 실패한 앱은 격리를 해제하지 않아야 합니다.',
          )
          assert.equal(
            await readFile(
              join(target, 'Contents', 'Resources', 'marker'),
              'utf8',
            ),
            'old',
          )
        } else {
          for (let i = 0; i < 100; i++) {
            if (
              (await readFile(
                join(target, 'Contents', 'Resources', 'marker'),
                'utf8',
              ).catch(() => '')) === 'new'
            )
              break
            await delay(50)
          }
          assert.equal(
            await readFile(
              join(target, 'Contents', 'Resources', 'marker'),
              'utf8',
            ),
            'new',
          )
          assert.doesNotMatch(
            (await run('/usr/bin/xattr', ['-r', target])).stdout,
            /com\.apple\.quarantine/,
          )
          assert.equal(
            (await run('/usr/bin/xattr', ['-p', 'dev.liteide.test', target])).stdout.trim(),
            'preserved',
          )
          await run('/usr/bin/codesign', ['--verify', '--deep', '--strict', target])
          await run(join(target, 'Contents', 'MacOS', 'test'))
        }
        assert.equal(
          (await run('/usr/bin/xattr', ['-p', 'com.apple.quarantine', unrelated])).stdout.trim(),
          quarantine,
          '업데이트 앱 밖의 다운로드는 변경하지 않아야 합니다.',
        )
        await delay(300)
      } finally {
        app.kill()
      }
    }
  },
)
