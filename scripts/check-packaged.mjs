import { execFileSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { join, resolve } from 'node:path'

const [platform, arch] = process.argv.slice(2)
const mac = process.platform === 'darwin' && platform === 'mac' && arch === 'arm64'
const win = process.platform === 'win32' && platform === 'win' && arch === 'x64'
if (!mac && !win) throw new Error('현재 OS에서 실행 가능한 플랫폼과 아키텍처를 지정해 주세요.')
const binary = mac
  ? resolve(`release/mac-${arch}/Lite IDE.app/Contents/MacOS/Lite IDE`)
  : join(process.env.LOCALAPPDATA, 'Programs', 'Lite IDE Native', 'Lite IDE.exe')
if (!existsSync(binary)) throw new Error('패키징한 앱을 찾지 못했습니다. ' + binary)
execFileSync(process.execPath, ['scripts/native.mjs', 'ui'], {
  stdio: 'inherit',
  windowsHide: true,
  env: { ...process.env, LITE_NATIVE_BINARY: binary },
})
