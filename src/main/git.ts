import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { lstat, mkdir, mkdtemp, opendir, readFile, realpath, rm, rmdir, stat, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { setTimeout as delay } from 'node:timers/promises'
import {
  basename,
  dirname,
  isAbsolute,
  join,
  relative,
  resolve,
  sep,
} from 'node:path'
import type {
  ChangedFile,
  SubRepository,
  IgnoredDirectory,
  RepositoryCommit,
  RepositoryBranch,
  RepositoryOverview,
  RepositorySnapshot,
  Worktree,
  WorktreeDeletionPreview,
  WorktreeFileAction,
} from '../shared/types.ts'

const execute = promisify(execFile)
const maxPreviewBytes = 1024 * 1024
const diffOptions = ['--no-ext-diff', '--no-textconv', '--no-color']
const binaryPreview = '바이너리 파일은 diff를 표시할 수 없습니다.'
const largePreview = '파일이 1MB를 초과하여 미리보기를 생략했습니다.'
const localGitEnvironment = { GIT_NO_LAZY_FETCH: '1', GIT_ALLOW_PROTOCOL: '' }

async function git(
  directory: string,
  args: string[],
  timeout = 15_000,
  maxBuffer = 16 * 1024 * 1024,
  environment?: NodeJS.ProcessEnv,
): Promise<string> {
  const { stdout } = await execute('git', ['--literal-pathspecs', '-C', directory, ...args], {
    encoding: 'utf8',
    windowsHide: true,
    timeout,
    maxBuffer,
    env: { ...process.env, GIT_OPTIONAL_LOCKS: '0', GIT_TERMINAL_PROMPT: '0', ...environment },
  })
  return stdout
}

export function parseStatus(output: string): ChangedFile[] {
  const entries = output.split('\0')
  const files: ChangedFile[] = []
  for (let index = 0; index < entries.length; index++) {
    const entry = entries[index]
    if (!entry) continue
    const status = entry.slice(0, 2)
    files.push({ path: entry.slice(3), status })
    // -z 형식의 이름 변경은 새 경로 다음에 이전 경로가 별도 필드로 옵니다.
    if (/[RC]/.test(status)) index++
  }
  return files
}

export function parseWorktrees(output: string): Worktree[] {
  const worktrees: Worktree[] = []
  let current: Worktree | undefined
  for (const entry of output.split(output.includes('\0') ? '\0' : /\r?\n/)) {
    if (entry.startsWith('worktree ')) {
      const path = entry.slice(9)
      current = {
        path: path.startsWith('"') ? JSON.parse(path) : path,
        branch: 'Detached HEAD',
      }
      worktrees.push(current)
    } else if (entry.startsWith('branch ') && current) {
      current.branch = entry.slice(7).replace(/^refs\/heads\//, '')
    }
  }
  return worktrees
}

export async function inspectRepository(
  directory: string,
): Promise<RepositorySnapshot> {
  try {
    const top = await git(directory, ['rev-parse', '--show-toplevel'])
    // .git이 사라진 하위 폴더를 상위 저장소의 작업 공간으로 오인하지 않습니다.
    if (pathKey(await realpath(top.trim())) !== pathKey(await realpath(directory)))
      throw new Error('Git 저장소 루트가 아닙니다.')
  } catch {
    return {
      isGitRepository: false,
      worktrees: [],
      changes: [],
      totalChanges: 0,
      ignored: [],
      totalIgnored: 0,
    }
  }
  const [status, worktreeList] = await Promise.all([
    git(directory, [
      'status',
      '--porcelain=v1',
      '-z',
      '--untracked-files=all',
      '--ignored=matching',
    ]),
    readWorktreeList(directory),
  ])
  const files = parseStatus(status)
  const changes = files.filter((file) => file.status !== '!!')
  const ignored = files.filter((file) => file.status === '!!')
  return {
    isGitRepository: true,
    worktrees: await Promise.all(
      parseWorktrees(worktreeList).map(async (tree) => ({
        ...tree,
        path: await realpath(tree.path).catch(() => resolve(tree.path)),
      })),
    ),
    changes: changes.slice(0, 200),
    totalChanges: changes.length,
    ignored: ignored.slice(0, 200),
    totalIgnored: ignored.length,
  }
}

// Git 메타데이터·의존성 폴더와 심볼릭 링크는 탐색하지 않습니다.
export async function readSubRepositories(directory: string): Promise<SubRepository[]> {
  const root = await realpath(directory)
  const repositories: SubRepository[] = []
  const excluded = new Set(['.git', 'node_modules', '.codegraph', '.venv', 'vendor'])
  async function visit(folder: string): Promise<void> {
    for await (const entry of await opendir(folder)) {
      if (!entry.isDirectory() || excluded.has(entry.name)) continue
      const child = join(folder, entry.name)
      const marker = await lstat(join(child, '.git')).catch((cause: NodeJS.ErrnoException) => {
        if (cause.code === 'ENOENT') return undefined
        throw cause
      })
      if (marker) {
        const path = relative(root, child).split(sep).join('/')
        try {
          const top = (await git(child, ['rev-parse', '--show-toplevel'])).trim()
          if (pathKey(await realpath(top)) !== pathKey(child)) continue
          const changes = parseStatus(await git(child, ['status', '--porcelain=v1', '-z', '--untracked-files=all']))
          repositories.push({ path, changes: changes.slice(0, 200).map((file) => ({ ...file, path: `${path}/${file.path}` })), totalChanges: changes.length })
        } catch (cause) {
          repositories.push({ path, changes: [], totalChanges: 0, error: cause instanceof Error ? cause.message : String(cause) })
        }
      }
      await visit(child)
    }
  }
  await visit(root)
  return repositories.sort((a, b) => a.path.localeCompare(b.path))
}

async function scopedFile(directory: string, file: string, allowMissing = false): Promise<string> {
  if (typeof file !== 'string' || !file || file.includes('\0'))
    throw new Error('잘못된 파일 경로입니다.')
  const root = await realpath(directory)
  const absolute = resolve(root, file)
  if (!workspaceContains(root, absolute) || pathKey(root) === pathKey(absolute) ||
    relative(root, absolute).split(sep).some((part) => part.toLowerCase() === '.git'))
    throw new Error('프로젝트 내부 파일만 확인할 수 있습니다.')
  const canonical = await realpath(absolute).catch((cause: NodeJS.ErrnoException) => {
    if (allowMissing && cause.code === 'ENOENT') return absolute
    throw cause
  })
  if (!workspaceContains(root, canonical) || relative(root, canonical).split(sep).some((part) => part.toLowerCase() === '.git'))
    throw new Error('프로젝트 내부 파일만 확인할 수 있습니다.')
  return absolute
}

export async function resolveFileActionTarget(directory: string, file: string, action: WorktreeFileAction) {
  if (typeof file !== 'string' || isAbsolute(file)) throw new Error('잘못된 파일 경로입니다.')
  const missing = (cause: NodeJS.ErrnoException) => {
    if (cause.code === 'ENOENT' || cause.code === 'ENOTDIR') return undefined
    throw cause
  }
  const root = await realpath(directory)
  const target = await scopedFile(root, file).catch(missing)
  const info = target && await stat(target).catch(missing)
  if (target && info) {
    if (!info.isFile() && !info.isDirectory()) throw new Error('열 수 없는 파일 형식입니다.')
    return { path: target, select: action === 'reveal' }
  }
  if (action === 'open') throw new Error('파일이 삭제되었거나 이동했습니다.')

  // 파일이 사라졌으면 Worktree 안에서 가장 가까운 상위 폴더를 엽니다.
  let folder = dirname(resolve(root, file))
  while (pathKey(folder) !== pathKey(root)) {
    const existing = await scopedFile(root, folder).catch(missing)
    if (existing && (await stat(existing).catch(missing))?.isDirectory())
      return { path: existing, select: false }
    folder = dirname(folder)
  }
  return { path: root, select: false }
}

export async function readIgnoredDirectory(directory: string, file: string, offset = 0): Promise<IgnoredDirectory> {
  if (!Number.isSafeInteger(offset) || offset < 0)
    throw new Error('잘못된 목록 위치입니다.')
  const absolute = await scopedFile(directory, file)
  if ((await lstat(absolute)).isSymbolicLink()) throw new Error('심볼릭 링크는 펼칠 수 없습니다.')
  const ignored = await git(directory, ['--no-literal-pathspecs', 'check-ignore', '--no-index', '--', file]).catch((cause: { code?: number }) => {
    if (cause.code === 1) return ''
    throw cause
  })
  if (!ignored) throw new Error('무시된 폴더만 펼칠 수 있습니다.')
  const tracked = new Set((await git(directory, ['ls-files', '--cached', '-z', '--', file])).split('\0'))
  const entries: ChangedFile[] = []
  let index = 0
  // 큰 의존성 폴더도 요청한 구간만 읽고 하위 폴더는 펼칠 때 조회합니다.
  for await (const entry of await opendir(absolute)) {
    if (entry.name.toLowerCase() === '.git') continue
    const path = `${file.replaceAll('\\', '/').replace(/\/$/, '')}/${entry.name}`
    if (tracked.has(path)) continue
    if (index++ < offset) continue
    if (entries.length === 200) return { entries, hasMore: true }
    entries.push({ path: `${path}${entry.isDirectory() ? '/' : ''}`, status: '!!' })
  }
  return { entries, hasMore: false }
}

export function compactRepositoryCommits(commits: RepositoryCommit[], tips: string[]): RepositoryCommit[] {
  const children = new Map<string, number>()
  for (const commit of commits) for (const parent of commit.parents)
    children.set(parent, (children.get(parent) ?? 0) + 1)
  const keep = new Set(tips)
  for (const commit of commits)
    if (commit.parents.length !== 1 || (children.get(commit.hash) ?? 0) > 1) keep.add(commit.hash)
  for (const commit of commits)
    if (commit.parents.length > 1) for (const parent of commit.parents) keep.add(parent)
  // 일반 커밋의 연속 구간만 접고 모든 브랜치 끝·분기점·병합점·루트는 보존합니다.
  const ancestors = new Map<string, string>()
  for (let index = commits.length - 1; index >= 0; index--) {
    const commit = commits[index]
    ancestors.set(commit.hash, keep.has(commit.hash) ? commit.hash : ancestors.get(commit.parents[0]) ?? commit.parents[0])
  }
  return commits.filter((commit) => keep.has(commit.hash)).map((commit) => ({
    ...commit, parents: [...new Set(commit.parents.map((parent) => ancestors.get(parent) ?? parent))],
  }))
}

export async function refreshRepositoryRemotes(directory: string): Promise<void> {
  await git(directory, ['fetch', '--all', '--no-tags'], 120_000)
}

export async function inspectRepositoryOverview(directory: string): Promise<RepositoryOverview> {
  const snapshot = await inspectRepository(directory)
  if (!snapshot.isGitRepository) throw new Error('Git 저장소가 아닙니다.')
  const branchOutput = await git(directory, ['for-each-ref', '--sort=refname',
    '--format=%(refname)%00%(objectname)%00%(subject)%00%(upstream:short)%00%(upstream:track)%00%(symref)', 'refs/heads/', 'refs/remotes/'])
  const branches: RepositoryBranch[] = branchOutput.split(/\r?\n/).filter(Boolean).flatMap((line) => {
    const [ref, commit, subject, upstream, tracking, symbolic] = line.split('\0')
    if (symbolic) return []
    return [{ ref, kind: ref.startsWith('refs/heads/') ? 'local' : 'remote',
      name: ref.replace(/^refs\/(heads|remotes)\//, ''), commit, subject, upstream, tracking }]
  })
  const workspaces = []
  // 동시에 실행되는 Git 프로세스 수를 제한해 Worktree가 많아도 UI를 방해하지 않습니다.
  for (let index = 0; index < snapshot.worktrees.length; index += 4) {
    workspaces.push(...await Promise.all(snapshot.worktrees.slice(index, index + 4).map(async (tree, offset) => {
      try {
        const state = index + offset === 0 && pathKey(tree.path) === pathKey(directory)
          ? snapshot : await inspectRepository(tree.path)
        if (!state.isGitRepository) throw new Error('Worktree의 Git 연결을 확인할 수 없습니다.')
        const commit = (await git(tree.path, ['rev-parse', '--verify', 'HEAD']).catch(() => '')).trim()
        return { ...tree, commit, main: index + offset === 0, changes: state.changes,
          totalChanges: state.totalChanges, ignored: state.ignored, totalIgnored: state.totalIgnored }
      } catch (cause) {
        return { ...tree, commit: '', main: index + offset === 0, changes: [], totalChanges: 0,
          ignored: [], totalIgnored: 0, error: cause instanceof Error ? cause.message : String(cause) }
      }
    })))
  }
  const tips = [...new Set([...branches.map((branch) => branch.commit), ...workspaces.map((tree) => tree.commit)].filter(Boolean))]
  const workspaceTips = [...new Set(workspaces.map((tree) => tree.commit).filter(Boolean))]
  const history = tips.length ? await git(directory, ['log', '--topo-order', '--branches', '--remotes',
    '--format=%H%x00%P%x00%s', ...workspaceTips, '--'], 60_000, 64 * 1024 * 1024) : ''
  const commits = history.split(/\r?\n/).filter(Boolean).map((line) => {
    const [hash, parents, subject] = line.split('\0')
    return { hash, parents: parents.split(' ').filter(Boolean), subject }
  })
  const graph = compactRepositoryCommits(commits, tips)
  return { branches, workspaces, commits: graph, totalCommits: commits.length, collapsedCommits: commits.length - graph.length }
}

export async function readDiff(
  directory: string,
  file: string,
): Promise<string> {
  const absolute = await scopedFile(directory, file, true)
  // 가장 가까운 하위 저장소에서 조회해야 삭제·스테이징·미추적 파일도 올바르게 비교합니다.
  let parent = dirname(absolute)
  while (workspaceContains(directory, parent) && pathKey(parent) !== pathKey(directory)) {
    const marker = await lstat(join(parent, '.git')).catch(() => undefined)
    if (marker) return readIgnoredFileDiff(directory, file, absolute)
    parent = dirname(parent)
  }
  const untracked = await git(directory, [
    'ls-files',
    '--others',
    '-z',
    '--',
    file,
  ])
  if (untracked.split('\0').includes(file.replaceAll('\\', '/')))
    return newFilePreview(file, await readPreviewContent(directory, file))
  const diff = await readRepositoryDiff(directory, file)
  if (diff) return diff

  // 바깥 저장소의 ls-files는 무시된 하위 Git 저장소 안의 파일을 반환하지 않습니다.
  const ignored = await git(directory, ['--no-literal-pathspecs', 'check-ignore', '--', absolute]).catch((cause: { code?: number }) => {
    if (cause.code === 1) return ''
    throw cause
  })
  return ignored ? readIgnoredFileDiff(directory, file, absolute) : ''
}

async function readRepositoryDiff(directory: string, file: string): Promise<string> {
  try {
    await git(directory, ['rev-parse', '--verify', 'HEAD'])
  } catch {
    const [staged, unstaged] = await Promise.all([
      git(directory, ['diff', ...diffOptions, '--cached', '--', file]),
      git(directory, ['diff', ...diffOptions, '--', file]),
    ])
    return staged + unstaged
  }
  return git(directory, ['diff', ...diffOptions, 'HEAD', '--', file])
}

async function readPreviewContent(directory: string, file: string): Promise<Buffer | string> {
  const absolute = resolve(directory, file)
  const info = await lstat(absolute)
  if (!info.isFile()) return '일반 파일이 아닙니다.'
  await scopedFile(directory, file)
  if (info.size > maxPreviewBytes) return largePreview
  const content = await readFile(absolute)
  return content.includes(0) ? binaryPreview : content
}

function newFilePreview(file: string, content: Buffer | string): string {
  if (typeof content === 'string') return content
  return `diff --git a/${file} b/${file}\nnew file\n--- /dev/null\n+++ b/${file}\n` +
    content.toString('utf8').split('\n').map((line) => `+${line}`).join('\n')
}

async function readIgnoredFileDiff(directory: string, file: string, absolute: string): Promise<string> {
  const content = await readPreviewContent(directory, file).catch((cause: NodeJS.ErrnoException) => {
    if (cause.code === 'ENOENT') return undefined
    throw cause
  })
  if (typeof content === 'string') return content

  const root = await realpath(directory)
  let parentPath = dirname(absolute)
  let parent = await realpath(parentPath).catch(() => undefined)
  while (!parent && workspaceContains(root, parentPath) && pathKey(parentPath) !== pathKey(root)) {
    parentPath = dirname(parentPath)
    parent = await realpath(parentPath).catch(() => undefined)
  }
  if (!parent) return ''
  if (!workspaceContains(root, parent) || relative(root, parent).split(sep).some((part) => part.toLowerCase() === '.git'))
    throw new Error('프로젝트 내부 파일만 확인할 수 있습니다.')
  const top = await git(parent, ['rev-parse', '--show-toplevel']).catch(() => '')
  const nested = top && await realpath(top.replace(/\r?\n$/, '')).catch(() => undefined)
  if (!nested || pathKey(nested) === pathKey(root) ||
    !workspaceContains(root, nested) || !workspaceContains(nested, parent))
    return content ? newFilePreview(file, content) : ''

  const nestedPath = relative(nested, absolute).split(sep).join('/')
  let before: string | undefined
  try {
    before = await git(nested, ['cat-file', 'blob', `HEAD:${nestedPath}`], 15_000, maxPreviewBytes, localGitEnvironment)
  } catch (cause) {
    const { code } = cause as { code?: number | string }
    if (code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER') return largePreview
    if (code !== 128) throw cause
  }
  if (before === undefined) return content ? newFilePreview(file, content) : ''
  if (before.includes('\0')) return binaryPreview
  if (content?.equals(Buffer.from(before))) return content.toString('utf8') || '변경 사항이 없습니다.'

  // 저장소의 필터를 실행하지 않고 HEAD의 원본과 작업 파일을 비교합니다.
  const scratch = await mkdtemp(join(tmpdir(), 'lite-ide-diff-'))
  const path = relative(root, absolute).split(sep).join('/')
  const oldPath = `a/${path}`
  const newPath = content ? `b/${path}` : '/dev/null'
  try {
    await mkdir(dirname(join(scratch, oldPath)), { recursive: true })
    await writeFile(join(scratch, oldPath), before, 'utf8')
    if (content) {
      await mkdir(dirname(join(scratch, newPath)), { recursive: true })
      await writeFile(join(scratch, newPath), content)
    }
    return await git(scratch, ['diff', '--no-index', '--no-prefix', ...diffOptions, '--', oldPath, newPath]).catch((cause: { code?: number; stdout?: string }) => {
      if (cause.code === 1 && cause.stdout) return cause.stdout
      throw cause
    })
  } finally {
    await rm(scratch, { recursive: true, force: true })
  }
}

export async function createWorktree(
  directory: string,
  branch: string,
  baseRef = 'HEAD',
  timeout = 120_000,
): Promise<Worktree> {
  if (typeof branch !== 'string' || !branch.trim() || branch.length > 100)
    throw new Error('브랜치 이름을 입력해 주세요.')
  await git(directory, ['check-ref-format', '--branch', branch])
  const base = await refreshWorktreeBase(directory, baseRef)
  const name = branch.replace(/[^a-zA-Z0-9._-]/g, '-')
  const path = join(
    dirname(directory),
    `${basename(directory)}-worktrees`,
    `${name}-${crypto.randomUUID().slice(0, 8)}`,
  )
  try {
    await git(directory, ['worktree', 'add', '-b', branch, path, base], timeout)
  } catch (error) {
    // 이번 호출이 등록한 경로와 브랜치만 되돌립니다.
    const snapshot = await inspectRepository(directory)
    const canonicalPath = await realpath(path).catch(() => resolve(path))
    const created = snapshot.worktrees.find((tree) =>
      pathKey(tree.path) === pathKey(canonicalPath) && tree.branch === branch)
    if (created) {
      try {
        await git(directory, ['worktree', 'remove', '--force', '--', path])
        await git(directory, ['branch', '-D', '--', branch])
      } catch {
        throw new Error(`Worktree 생성과 정리를 완료하지 못했습니다. 남은 작업 폴더를 확인해 주세요: ${path}`, { cause: error })
      }
    }
    throw error
  }
  // Git이 정규화한 경로를 사용해 Windows의 짧은 경로·드라이브 표기 차이를 없앱니다.
  const snapshot = await inspectRepository(directory)
  const created = snapshot.worktrees.find((tree) => tree.branch === branch)
  if (!created) throw new Error('생성한 Worktree 경로를 확인하지 못했습니다.')
  return created
}

async function refreshWorktreeBase(
  directory: string,
  baseRef: string,
): Promise<string> {
  // 입력을 먼저 검증하고, fetch가 끝난 뒤 생성에 사용할 commit을 확정합니다.
  await resolveBaseRef(directory, baseRef)
  const localRef = baseRef === 'HEAD'
    ? (await git(directory, ['symbolic-ref', '-q', 'HEAD']).catch(() => '')).trim()
    : baseRef.startsWith('refs/heads/') ? baseRef : ''
  let upstream = ''
  if (localRef) {
    const output = await git(directory, [
      'for-each-ref', '--format=%(refname)%00%(upstream)', localRef,
    ])
    upstream = output.split(/\r?\n/)
      .find((line) => line.startsWith(`${localRef}\0`))?.split('\0')[1] || ''
  }
  const remotes = (await git(directory, ['remote']))
    .split(/\r?\n/).filter(Boolean)
  for (const remote of remotes) {
    try {
      await git(directory, ['fetch', '--prune', '--no-tags', '--', remote], 120_000)
    } catch (cause) {
      throw new Error(
        `원격 ${remote}의 최신 형상을 가져오지 못했습니다. 연결과 인증을 확인한 뒤 다시 시도해 주세요.`,
        { cause },
      )
    }
  }
  const branches = await listBranches(directory)
  let latestRef = upstream || baseRef
  if (!upstream && localRef) {
    const branch = localRef.slice('refs/heads/'.length)
    const candidates = remotes
      .map((remote) => `refs/remotes/${remote}/${branch}`)
      .filter((ref) => branches.includes(ref))
    const origin = `refs/remotes/origin/${branch}`
    if (candidates.includes(origin)) latestRef = origin
    else if (candidates.length === 1) latestRef = candidates[0]
    else if (candidates.length > 1)
      throw new Error('같은 이름의 원격 브랜치가 여러 개입니다. 기준 원격 브랜치를 직접 선택해 주세요.')
  }
  if (
    latestRef.startsWith('refs/remotes/') &&
    !remotes.some((remote) => latestRef.startsWith(`refs/remotes/${remote}/`))
  )
    throw new Error('기준 브랜치의 원격 저장소가 없습니다. 기준 브랜치를 다시 선택해 주세요.')
  return resolveBaseRef(directory, latestRef)
}

export async function requireLinkedWorktree(directory: string): Promise<void> {
  let directories: [string, string]
  try {
    const top = await git(directory, ['rev-parse', '--show-toplevel'])
    if (
      pathKey(await realpath(top.trim())) !== pathKey(await realpath(directory))
    )
      throw new Error('Worktree 루트가 아닙니다.')
    directories = await Promise.all([
      git(directory, ['rev-parse', '--absolute-git-dir']),
      git(directory, ['rev-parse', '--path-format=absolute', '--git-common-dir']),
    ])
  } catch {
    throw new Error(
      'Worktree 폴더가 없거나 Git 연결이 끊어졌습니다. 작업 삭제에서 로컬 기록을 정리한 뒤 새 작업을 만들어 주세요.',
    )
  }
  const [gitDirectory, commonDirectory] = directories
  if (pathKey(gitDirectory.trim()) === pathKey(commonDirectory.trim()))
    throw new Error('새 작업을 만들어 전용 Worktree에서 실행해 주세요.')
}

async function readWorktreeList(directory: string): Promise<string> {
  // Git 2.33 등에서 -z가 지원되지 않아도 경로와 기존 신뢰 확인을 이어갑니다.
  return git(directory, ['worktree', 'list', '--porcelain', '-z']).catch(() =>
    git(directory, ['-c', 'core.quotePath=false', 'worktree', 'list', '--porcelain']),
  )
}

export async function registeredWorktreeRoot(directory: string): Promise<string | undefined> {
  const workspace = await realpath(directory)
  const list = async (cwd: string) => parseWorktrees(await readWorktreeList(cwd))
  const [primary] = await list(workspace)
  if (!primary) return undefined
  const root = await realpath(primary.path)
  if (pathKey(root) === pathKey(workspace)) return undefined
  // 원본 저장소에서 등록을 확인해야 다른 폴더가 복사한 .git 포인터를 신뢰하지 않습니다.
  const [owner, ...linked] = await list(root)
  if (!owner || pathKey(await realpath(owner.path)) !== pathKey(root)) return undefined
  for (const tree of linked) {
    const path = await realpath(tree.path).catch(() => undefined)
    if (path && pathKey(path) === pathKey(workspace)) return root
  }
  return undefined
}

export async function listBranches(directory: string): Promise<string[]> {
  const output = await git(directory, [
    'for-each-ref',
    '--format=%(refname)%00%(symref)',
    'refs/heads/',
    'refs/remotes/',
  ])
  return output
    .split(/\r?\n/)
    .filter((line) => line.endsWith('\0'))
    .map((line) => line.slice(0, -1))
    .filter((ref) => /^refs\/(heads|remotes)\/.+/.test(ref))
}

export async function resolveBaseRef(
  directory: string,
  baseRef: string,
): Promise<string> {
  if (
    typeof baseRef !== 'string' ||
    (baseRef !== 'HEAD' && !(await listBranches(directory)).includes(baseRef))
  )
    throw new Error('사용 가능한 기준 브랜치를 선택해 주세요.')
  const commit = (
    await git(directory, [
      'rev-parse',
      '--verify',
      '--end-of-options',
      `${baseRef}^{commit}`,
    ])
  ).trim()
  if (!/^[a-f0-9]{40,64}$/.test(commit))
    throw new Error('기준 브랜치의 commit을 확인하지 못했습니다.')
  return commit
}

export const pathKey = (path: string) => {
  const value = resolve(path)
  return process.platform === 'win32' ? value.toLowerCase() : value
}

export function workspaceContains(directory: string, path: string) {
  const root = pathKey(directory),
    target = pathKey(path)
  return (
    root === target || target.startsWith(root.endsWith(sep) ? root : root + sep)
  )
}

export async function resolveWorktreePath(target: string) {
  if (typeof target !== 'string' || !isAbsolute(target))
    throw new Error('올바른 Worktree 경로를 선택해 주세요.')
  return realpath(target).catch((error: NodeJS.ErrnoException) => {
    if (error.code !== 'ENOENT') throw error
    return resolve(target)
  })
}

export async function inspectWorktreeDeletion(
  directory: string,
  target: string,
  protectedPaths: string[] = [],
): Promise<WorktreeDeletionPreview> {
  const canonicalTarget = await resolveWorktreePath(target)
  const snapshot = await inspectRepository(directory)
  if (!snapshot.isGitRepository)
    throw new Error('프로젝트의 Git 저장소를 확인할 수 없습니다.')
  if (
    pathKey(snapshot.worktrees[0].path) === pathKey(canonicalTarget) ||
    protectedPaths.some((path) => workspaceContains(canonicalTarget, path))
  )
    throw new Error(
      '기본 작업 공간이나 별도로 연 프로젝트는 삭제할 수 없습니다.',
    )
  const member = snapshot.worktrees.find(
    (tree) => pathKey(tree.path) === pathKey(canonicalTarget),
  )
  if (!member) return { localOnly: true, branch: null, totalChanges: 0 }
  try {
    await requireLinkedWorktree(canonicalTarget)
  } catch {
    return { localOnly: true, branch: null, totalChanges: 0 }
  }
  const status = await git(canonicalTarget, [
    'status', '--porcelain=v1', '-z', '--untracked-files=all',
  ])
  return {
    localOnly: false,
    branch: member.branch === 'Detached HEAD' ? null : member.branch,
    totalChanges: parseStatus(status).length,
  }
}

interface WorktreeDirectoryEntry {
  identity: string
  modified: string
  children?: Map<string, WorktreeDirectoryEntry>
}

async function worktreeEntryInfo(target: string) {
  const info = await lstat(target, { bigint: true }).catch((error: NodeJS.ErrnoException) => {
    if (error.code !== 'ENOENT') throw error
    return undefined
  })
  if (!info) return undefined
  return {
    identity: `${info.dev}:${info.ino}:${info.birthtimeNs}:${info.isDirectory()}`,
    modified: `${info.mtimeNs}:${info.size}`,
    directory: info.isDirectory(),
  }
}

export async function captureWorktreeDirectory(target: string): Promise<WorktreeDirectoryEntry | undefined> {
  const info = await worktreeEntryInfo(target)
  if (!info) return undefined
  const entry: WorktreeDirectoryEntry = { identity: info.identity, modified: info.modified }
  // lstat으로 링크를 구분하여 외부 폴더나 Windows junction 안으로 들어가지 않습니다.
  if (info.directory) {
    entry.children = new Map()
    const directory = await opendir(target).catch((error: NodeJS.ErrnoException) => {
      if (error.code !== 'ENOENT') throw error
      return undefined
    })
    if (!directory) return undefined
    for await (const child of directory) {
      const captured = await captureWorktreeDirectory(join(target, child.name))
      if (captured) entry.children.set(child.name, captured)
    }
  }
  return entry
}

export async function removeCapturedWorktreeDirectory(
  target: string,
  captured: WorktreeDirectoryEntry | undefined,
): Promise<void> {
  async function removeEntry(path: string, entry: WorktreeDirectoryEntry) {
    const current = await worktreeEntryInfo(path)
    if (!current || current.identity !== entry.identity) return
    if (entry.children) {
      for (const [name, child] of entry.children)
        await removeEntry(join(path, name), child)
      try {
        await rmdir(path)
      } catch (error) {
        // 새 파일이 남은 하위 폴더는 보존하고 다른 잔여 파일 정리를 계속합니다.
        if (!['ENOENT', 'ENOTEMPTY'].includes((error as NodeJS.ErrnoException).code ?? '')) throw error
      }
    } else if (current.modified === entry.modified) {
      await rm(path, { force: true })
    }
  }
  await removeEmptyWorktreeDirectory(target, async () => {
    if (captured) await removeEntry(target, captured)
    else await rmdir(target)
    if (await worktreeEntryInfo(target))
      throw Object.assign(new Error(`새로 생성되거나 변경된 파일 또는 사용 중인 폴더가 남아 있습니다: ${target}`), { code: 'ENOTEMPTY' })
  })
}

export async function removeEmptyWorktreeDirectory(
  target: string,
  removeDirectory: (path: string) => Promise<void> = rmdir,
): Promise<void> {
  for (let attempt = 0; ; attempt++) {
    try {
      // 기본 동작은 빈 폴더만 정리하며 잔여 파일 정리도 같은 재시도 정책을 사용합니다.
      await removeDirectory(target)
      return
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code
      if (code === 'ENOENT') return
      if (attempt >= 4 || !['EBUSY', 'EPERM', 'EACCES', 'ENOTEMPTY'].includes(code ?? ''))
        throw error
      // Windows에서 종료한 프로세스의 디렉터리 핸들이 해제될 시간을 줍니다.
      await delay(100 * (attempt + 1))
    }
  }
}

export async function removeWorktree(
  directory: string,
  target: string,
  protectedPaths: string[] = [],
  discardChanges = false,
  localOnly = false,
): Promise<{ warning?: string }> {
  const canonicalTarget = await resolveWorktreePath(target)
  const preview = await inspectWorktreeDeletion(
    directory, canonicalTarget, protectedPaths,
  )
  if (localOnly) {
    if (!preview.localOnly)
      throw new Error(
        'Worktree가 다시 연결되었습니다. 삭제 내용을 다시 확인해 주세요.',
      )
    return {
      warning: 'Git 연결이 끊어진 작업의 로컬 기록만 정리했습니다. 남아 있는 폴더와 로컬 브랜치는 보존했습니다.',
    }
  }
  const snapshot = await inspectRepository(directory)
  const member = snapshot.worktrees.find(
    (tree) => pathKey(tree.path) === pathKey(canonicalTarget),
  )
  if (!member)
    throw new Error('이 프로젝트에 등록된 Worktree만 삭제할 수 있습니다.')
  if (
    pathKey(snapshot.worktrees[0].path) === pathKey(canonicalTarget) ||
    protectedPaths.some((path) => pathKey(path) === pathKey(canonicalTarget))
  )
    throw new Error(
      '기본 작업 공간이나 별도로 연 프로젝트는 삭제할 수 없습니다.',
    )
  await requireLinkedWorktree(canonicalTarget)
  const status = await git(canonicalTarget, [
    'status',
    '--porcelain=v1',
    '-z',
    '--untracked-files=all',
  ])
  if (status && !discardChanges)
    throw new Error(
      '변경 파일 또는 추적하지 않는 파일이 있어 삭제할 수 없습니다.',
    )
  let branchRef: string | null
  try {
    branchRef = (
      await git(canonicalTarget, ['symbolic-ref', '--quiet', 'HEAD'])
    ).trim()
  } catch (error) {
    if ((error as { code?: unknown }).code !== 1) throw error
    branchRef = null
  }
  const branch = branchRef?.startsWith('refs/heads/')
    ? branchRef.slice(11)
    : null
  if (
    branch &&
    snapshot.worktrees.some(
      (tree) =>
        pathKey(tree.path) !== pathKey(canonicalTarget) &&
        tree.branch === branch,
    )
  )
    throw new Error(
      `로컬 브랜치 ${branch}를 다른 Worktree에서도 사용하고 있어 삭제할 수 없습니다.`,
    )
  // Git 자체가 잠금·서브모듈 등 추가 보호 조건을 검사합니다.
  let warning: string | undefined
  // Git이 일부만 삭제해도 삭제 시작 당시 파일만 정리할 수 있도록 기록합니다.
  const captured = await captureWorktreeDirectory(canonicalTarget)
  try {
    // node_modules가 큰 Windows Worktree 삭제를 일반 조회 제한 시간으로 중단하지 않습니다.
    await git(
      directory,
      ['worktree', 'remove', ...(discardChanges ? ['--force'] : []), '--', canonicalTarget],
      10 * 60_000,
    )
  } catch (error) {
    const after = await inspectRepository(directory)
    if (
      !after.isGitRepository ||
      after.worktrees.some((tree) => pathKey(tree.path) === pathKey(canonicalTarget))
    )
      throw error
    try {
      await removeCapturedWorktreeDirectory(canonicalTarget, captured)
    } catch (cleanupError) {
      // 파일이 남았거나 잠금이 계속되면 경로를 알려 수동으로 복구할 수 있게 합니다.
      warning = `Git 등록은 해제되었지만 폴더를 삭제하지 못했습니다: ${canonicalTarget}\n이 폴더를 사용하는 터미널이나 프로그램을 닫고 남아 있는 폴더를 확인해 주세요. ${cleanupError instanceof Error ? cleanupError.message : String(cleanupError)}`
    }
  }
  if (branch) {
    try {
      await git(directory, ['branch', '-D', '--', branch])
    } catch (error) {
      return {
        warning: [
          warning,
          `${warning ? 'Worktree 등록은 해제되었지만' : 'Worktree 폴더는 삭제되었지만'} 로컬 브랜치 ${branch}를 삭제하지 못했습니다. ${error instanceof Error ? error.message : String(error)}`,
        ].filter(Boolean).join('\n'),
      }
    }
  }
  return warning ? { warning } : {}
}
