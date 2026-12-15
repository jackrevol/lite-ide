import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

process.chdir(fileURLToPath(new URL('..', import.meta.url)))
const [action, ...args] = process.argv.slice(2)
const windows = process.platform === 'win32'
const manifest = 'native/Cargo.toml'
const version = JSON.parse(readFileSync('package.json')).version
const lock = JSON.parse(readFileSync('package-lock.json'))
const rustVersion = readFileSync(manifest, 'utf8').match(/^version = "([\d.]+)"/m)?.[1]
if ([rustVersion, lock.version, lock.packages[''].version].some((v) => v !== version)) {
  throw new Error('Cargo.toml과 npm 패키지 버전이 일치하지 않습니다.')
}
const localCargo = join(
  process.env.CARGO_HOME || join(homedir(), '.cargo'),
  'bin',
  windows ? 'cargo.exe' : 'cargo',
)
const cargo = process.env.CARGO || (existsSync(localCargo) ? localCargo : 'cargo')
const run = (binary, params, options = {}) =>
  execFileSync(binary, params, { stdio: 'inherit', ...options })
const rust = (cmd, ...params) =>
  run(cargo, [cmd, '--manifest-path', manifest, '--locked', ...params])
const build = () => rust('build', '--release')
const target = resolve(process.env.CARGO_TARGET_DIR || 'native/target')
const binary = join(target, 'release', windows ? 'lite-ide-native.exe' : 'lite-ide-native')

switch (action) {
  case 'start':
    rust('run', '--release', '--', ...args)
    break
  case 'build':
    build()
    break
  case 'test':
    rust('test', '--release', ...args)
    break
  case 'ui':
    build()
    if (args.includes('--compare-native') || args.includes('--electron')) {
      run(process.execPath, ['scripts/prepare-pty.cjs'])
      run(process.execPath, ['node_modules/electron-vite/bin/electron-vite.js', 'build'])
      run(process.execPath, ['scripts/check-ui.mjs', ...args], {
        env: { ...process.env, LITE_NATIVE_BINARY: process.env.LITE_NATIVE_BINARY || binary },
      })
    } else {
      run(process.execPath, ['native/smoke.mjs', binary])
    }
    break
  case 'mac':
    run('sh', ['native/package-mac.sh', args[0] || 'arm64'])
    break
  case 'win': {
    const triple = windows ? 'x86_64-pc-windows-msvc' : 'x86_64-pc-windows-gnu'
    rust('build', '--release', '--target', triple)
    mkdirSync('release', { recursive: true })
    const nsis = windows
      ? [process.env['ProgramFiles(x86)'], process.env.ProgramFiles]
          .filter(Boolean)
          .map((dir) => join(dir, 'NSIS', 'makensis.exe'))
          .find(existsSync)
      : undefined
    const define = windows ? '/D' : '-D'
    run(nsis || 'makensis', [
      define + 'VERSION=' + version,
      define + 'BINARY=' + join(target, triple, 'release', 'lite-ide-native.exe'),
      define + 'OUTPUT=' + resolve('release', 'Lite-IDE-' + version + '-win-x64.exe'),
      resolve('native/installer.nsi'),
    ])
    break
  }
  default:
    throw new Error('지원하지 않는 네이티브 빌드 명령입니다.')
}
