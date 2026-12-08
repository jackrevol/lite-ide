import { realpath, stat } from 'node:fs/promises'
import { homedir } from 'node:os'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { isTerminalDocument, terminalFilePath } from '../shared/terminal-file-links.ts'

export async function resolveTerminalFile(workspace: string, value: unknown) {
  if (typeof value !== 'string' || !value || /[\x00-\x1f\x7f]/.test(value))
    throw new Error('잘못된 파일 경로입니다.')

  let path: string
  if (/^file:\/\//i.test(value)) {
    const uri = new URL(value)
    if (uri.hostname) throw new Error('로컬 파일 링크만 열 수 있습니다.')
    path = fileURLToPath(uri)
  } else {
    if (/^[a-z][\w+.-]*:/i.test(value) && !/^[a-z]:[/\\]/i.test(value))
      throw new Error('지원하지 않는 파일 링크입니다.')
    path = terminalFilePath(value)
  }
  const absolute = /^~[/\\]/.test(path) ? resolve(homedir(), path.slice(2)) : resolve(workspace, path)
  if (process.platform === 'win32' && (!/^[a-z]:\\/i.test(absolute) || absolute.slice(2).includes(':')))
    throw new Error('로컬 파일 링크만 열 수 있습니다.')
  if (!isTerminalDocument(absolute))
    throw new Error('기본 앱으로 열 수 있는 파일 형식이 아닙니다.')
  const canonical = await realpath(absolute).catch((cause: NodeJS.ErrnoException) => {
    if (cause.code === 'ENOENT' || cause.code === 'ENOTDIR') throw new Error('파일이 삭제되었거나 이동했습니다.')
    throw cause
  })
  if (process.platform === 'win32' && !/^[a-z]:\\/i.test(canonical))
    throw new Error('로컬 파일 링크만 열 수 있습니다.')
  if (!isTerminalDocument(canonical) || !(await stat(canonical)).isFile())
    throw new Error('기본 앱으로 열 수 있는 파일이 아닙니다.')
  return canonical
}
