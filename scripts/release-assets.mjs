import { createHash } from 'node:crypto'
import { readFile, readdir, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

export async function prepareInstallers(directory, version) {
  const names = [
    `Lite-IDE-${version}-win-x64.exe`,
    `Lite-IDE-${version}-mac-arm64.dmg`,
  ]
  const files = await readdir(directory)
  if (
    files.length !== names.length ||
    names.some((name) => !files.includes(name))
  )
    throw new Error(
      'Windows x64와 macOS Apple Silicon 설치 파일 두 개가 필요합니다.',
    )
  const sums = []
  for (const name of names) {
    const content = await readFile(join(directory, name))
    if (!content.length) throw new Error(`빈 설치 파일: ${name}`)
    sums.push(`${createHash('sha256').update(content).digest('hex')}  ${name}`)
  }
  await writeFile(
    join(directory, 'SHA256SUMS.txt'),
    `${sums.join('\n')}\n`,
    'utf8',
  )
  return names
}
