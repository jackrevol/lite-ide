import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  readDiff,
  parseStatus,
  parseWorktrees,
  createWorktree,
  removeWorktree,
  removeEmptyWorktreeDirectory,
  captureWorktreeDirectory,
  removeCapturedWorktreeDirectory,
  listBranches,
  requireLinkedWorktree,
  registeredWorktreeRoot,
  inspectWorktreeDeletion,
  inspectRepository,
  inspectRepositoryOverview,
  compactRepositoryCommits,
  refreshRepositoryRemotes,
  readIgnoredDirectory,
  readSubRepositories,
} from './git.ts'
import { validateCloneInput } from './clone.ts'
import { execFileSync, spawn } from 'node:child_process'
import { once } from 'node:events'
import {
  mkdtemp,
  mkdir,
  writeFile,
  readFile,
  stat,
  rm,
  realpath,
  rmdir,
  symlink,
} from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

test('원본 Git 저장소에서 등록이 확인된 Worktree만 신뢰를 이어받을 수 있다', async (t) => {
  const directory = await realpath(await mkdtemp(join(tmpdir(), 'lite-worktree-trust-')))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const root = join(directory, '원본 저장소')
  const linked = join(directory, 'linked')
  const unregistered = join(directory, 'unregistered')
  await Promise.all([mkdir(root), mkdir(unregistered)])
  const git = (...args: string[]) => execFileSync('git', ['-C', root, ...args], { windowsHide: true })
  git('init', '--initial-branch=main')
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty', '-m', 'base')
  git('worktree', 'add', '-b', 'linked', linked)
  await writeFile(join(unregistered, '.git'), await readFile(join(linked, '.git')))
  assert.equal(await registeredWorktreeRoot(linked), await realpath(root))
  assert.equal(await registeredWorktreeRoot(root), undefined)
  assert.equal(await registeredWorktreeRoot(unregistered), undefined)
})

test('무시된 파일은 변경 수에서 분리하고 큰 폴더는 나눠 조회하며 Git 인덱스를 보존한다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-ignored-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (...args: string[]) => execFileSync('git', ['--literal-pathspecs', '-C', root, ...args], { encoding: 'utf8', windowsHide: true })
  git('init', '--initial-branch=main')
  await writeFile(join(root, '.gitignore'), '.env\ncache/\n*.log\n', 'utf8')
  await writeFile(join(root, 'tracked.log'), 'before\n', 'utf8')
  git('add', '.gitignore')
  git('add', '-f', 'tracked.log')
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'base')
  await writeFile(join(root, 'tracked.log'), 'after\n', 'utf8')
  await writeFile(join(root, '.env'), 'IGNORED_CONTENT\n', 'utf8')
  await writeFile(join(root, 'untracked.txt'), 'new\n', 'utf8')
  await mkdir(join(root, 'cache', '하위'), { recursive: true })
  await writeFile(join(root, 'cache', '하위', 'file[1].txt'), '중첩 무시 파일\n', 'utf8')
  await Promise.all(Array.from({ length: 201 }, (_, index) => writeFile(join(root, 'cache', `${index}.log`), 'cache\n', 'utf8')))
  const snapshot = await inspectRepository(root)
  assert.deepEqual(snapshot.ignored.map((file) => file.path).sort(), ['.env', 'cache/'])
  assert.equal(snapshot.totalIgnored, 2)
  assert.equal(snapshot.totalChanges, 2)
  assert.equal(snapshot.changes.some((file) => file.status === '!!'), false)
  await writeFile(join(root, 'cache', 'keep.txt'), 'tracked\n', 'utf8')
  git('add', '-f', 'cache/keep.txt')
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'tracked cache')
  const first = await readIgnoredDirectory(root, 'cache/')
  const second = await readIgnoredDirectory(root, 'cache/', 200)
  assert.equal(first.entries.length, 200)
  assert.equal(first.hasMore, true)
  assert.equal(second.entries.length, 2)
  assert.equal(second.hasMore, false)
  assert.equal(new Set([...first.entries, ...second.entries].map((file) => file.path)).size, 202)
  assert.equal([...first.entries, ...second.entries].some((file) => file.path === 'cache/keep.txt'), false)
  assert.match(await readDiff(root, '.env'), /\+IGNORED_CONTENT/)
  assert.match(await readDiff(root, 'cache/하위/file[1].txt'), /\+중첩 무시 파일/)
  assert.match(await readDiff(root, 'tracked.log'), /-before\n\+after/)
  assert.equal(await readDiff(root, 'cache/keep.txt'), '')
  assert.equal(git('diff', '--cached'), '')
  assert.equal(git('ls-files', '--error-unmatch', 'tracked.log').trim(), 'tracked.log')
  await assert.rejects(readIgnoredDirectory(root, 'cache/', -1), /목록 위치/)
  await assert.rejects(readIgnoredDirectory(root, '.git'), /프로젝트 내부/)
  await assert.rejects(readDiff(root, '.git/config'), /프로젝트 내부/)
  await assert.rejects(readDiff(root, '../outside'), /프로젝트 내부/)
  await writeFile(join(root, 'cache', 'binary'), Buffer.from([0, 1, 2]))
  assert.match(await readDiff(root, 'cache/binary'), /바이너리/)
  await writeFile(join(root, 'cache', 'large'), 'x'.repeat(1024 * 1024 + 1), 'utf8')
  assert.match(await readDiff(root, 'cache/large'), /1MB/)
  await rm(join(root, 'tracked.log'))
  assert.match(await readDiff(root, 'tracked.log'), /deleted file/)
})

test('무시된 하위 저장소의 파일은 해당 저장소의 HEAD와 비교하고 기록이 없으면 현재 내용을 표시한다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-ignored-repo-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (cwd: string, ...args: string[]) =>
    execFileSync('git', ['--literal-pathspecs', '-C', cwd, ...args], { encoding: 'utf8', windowsHide: true })
  git(root, 'init', '--initial-branch=main')
  await writeFile(join(root, '.gitignore'), 'cache/\n', 'utf8')
  const nested = join(root, 'cache', 'nested')
  await mkdir(nested, { recursive: true })
  git(nested, 'init', '--initial-branch=main')
  await writeFile(join(nested, 'file[1].txt'), 'before\n', 'utf8')
  git(nested, 'add', '-f', 'file[1].txt')
  git(nested, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'base')
  const tracked = 'cache/nested/file[1].txt'
  assert.equal(await readDiff(root, tracked), 'before\n')

  await writeFile(join(nested, 'file[1].txt'), 'after\n', 'utf8')
  await writeFile(join(nested, 'file[2].txt'), 'untracked\n', 'utf8')
  await writeFile(join(nested, '.gitattributes'), '*.txt filter=fixture\n', 'utf8')
  git(nested, 'config', 'filter.fixture.clean', 'exit 1')
  git(nested, 'config', 'filter.fixture.required', 'true')
  assert.ok((await readIgnoredDirectory(root, 'cache/nested/')).entries.some(({ path }) => path === tracked))
  assert.match(await readDiff(root, tracked), /-before\n\+after/)
  assert.match(await readDiff(root, 'cache/nested/file[2].txt'), /\+untracked/)
  assert.equal(git(nested, 'diff', '--cached'), '')

  await rm(join(nested, 'file[1].txt'))
  assert.match(await readDiff(root, tracked), /deleted file mode[\s\S]*-before/)
})

test('무시된 폴더의 외부 심볼릭 링크는 내용을 읽거나 펼치지 않는다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-ignored-link-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (...args: string[]) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', windowsHide: true })
  git('init')
  await writeFile(join(root, '.gitignore'), 'cache/\n', 'utf8')
  await mkdir(join(root, 'cache'))
  const outside = await realpath(await mkdtemp(join(tmpdir(), 'lite-ignored-outside-')))
  t.after(() => rm(outside, { recursive: true, force: true }))
  await writeFile(join(outside, 'secret.txt'), 'outside', 'utf8')
  await symlink(outside, join(root, 'cache', 'link'), process.platform === 'win32' ? 'junction' : 'dir')
  await assert.rejects(readIgnoredDirectory(root, 'cache/link'), /프로젝트 내부/)
  await assert.rejects(readDiff(root, 'cache/link/secret.txt'), /프로젝트 내부/)
  await symlink(join(root, '.git'), join(root, 'cache', 'metadata'), process.platform === 'win32' ? 'junction' : 'dir')
  await assert.rejects(readDiff(root, 'cache/metadata/config'), /프로젝트 내부/)
})

test('브랜치 트리는 로컬·외부 Worktree·Detached HEAD와 커밋 분기 및 변경을 함께 반환한다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-overview-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (cwd: string, ...args: string[]) => execFileSync('git', ['-C', cwd, ...args], { encoding: 'utf8', windowsHide: true })
  const commit = (cwd: string, subject: string) => git(cwd, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty', '-m', subject)
  git(root, 'init', '--initial-branch=main')
  await writeFile(join(root, '.gitignore'), '*.log\n', 'utf8')
  git(root, 'add', '.')
  commit(root, 'base')
  const base = git(root, 'rev-parse', 'HEAD').trim()
  git(root, 'branch', 'unattached')
  const linked = join(root, '외부 Worktree')
  const detached = join(root, 'detached')
  git(root, 'worktree', 'add', '-b', 'feature/test', linked)
  commit(linked, 'feature')
  commit(root, 'main change')
  git(root, 'worktree', 'add', '--detach', detached, base)
  commit(detached, 'detached change')
  await writeFile(join(root, 'local.txt'), 'local\n', 'utf8')
  await writeFile(join(linked, 'working.txt'), 'worktree\n', 'utf8')
  await writeFile(join(linked, 'cache.log'), 'ignored\n', 'utf8')
  const overview = await inspectRepositoryOverview(linked)
  assert.deepEqual(overview.branches.map((branch) => branch.name), ['feature/test', 'main', 'unattached'])
  assert.equal(overview.workspaces.length, 3)
  assert.equal(overview.workspaces.find((tree) => tree.main)?.path, root)
  assert.ok(overview.workspaces.find((tree) => tree.path === root)?.changes.some((file) => file.path === 'local.txt'))
  const work = overview.workspaces.find((tree) => tree.path === linked)!
  assert.equal(work.totalChanges, 1)
  assert.equal(work.totalIgnored, 1)
  const orphan = overview.workspaces.find((tree) => tree.path === detached)!
  assert.equal(orphan.branch, 'Detached HEAD')
  assert.ok(overview.commits.some((item) => item.hash === orphan.commit && item.subject === 'detached change'))
  assert.equal(overview.commits.filter((item) => item.parents.includes(base)).length, 3)
  assert.equal(overview.totalCommits, 4)
  assert.equal(overview.collapsedCommits, 0)
  await rm(linked, { recursive: true, force: true })
  const broken = (await inspectRepositoryOverview(root)).workspaces.find((tree) => tree.path === linked)!
  assert.ok(broken.error)
})

test('전체 형상은 300개보다 오래된 브랜치·분기·병합을 보존하고 중간 경로만 접는다', () => {
  const chain = Array.from({ length: 501 }, (_, index) => ({
    hash: `c${500 - index}`, parents: index === 500 ? [] : [`c${499 - index}`], subject: 'middle',
  }))
  const graph = compactRepositoryCommits([
    { hash: 'merge', parents: ['c500', 'feature'], subject: 'merge' },
    { hash: 'feature', parents: ['c100'], subject: 'feature' },
    ...chain,
  ], ['merge', 'c500', 'c10', 'feature'])
  assert.deepEqual(graph.map((item) => item.hash), ['merge', 'feature', 'c500', 'c100', 'c10', 'c0'])
  assert.deepEqual(graph.find((item) => item.hash === 'c500')?.parents, ['c100'])
  assert.deepEqual(graph.find((item) => item.hash === 'c100')?.parents, ['c10'])
  assert.deepEqual(graph.find((item) => item.hash === 'merge')?.parents, ['c500', 'feature'])
})

test('브랜치 참조가 사라진 병합도 양쪽 부모 경로를 보존한다', () => {
  const graph = compactRepositoryCommits([
    { hash: 'merge', parents: ['left', 'right'], subject: 'merge' },
    { hash: 'left', parents: ['left-middle'], subject: 'left' },
    { hash: 'left-middle', parents: ['base'], subject: '' },
    { hash: 'right', parents: ['right-middle'], subject: 'right' },
    { hash: 'right-middle', parents: ['base'], subject: '' },
    { hash: 'base', parents: [], subject: 'base' },
  ], ['merge'])
  assert.deepEqual(graph.map((commit) => commit.hash), ['merge', 'left', 'right', 'base'])
  assert.deepEqual(graph[0].parents, ['left', 'right'])
  assert.deepEqual(graph[1].parents, ['base'])
  assert.deepEqual(graph[2].parents, ['base'])
})

test('원격 전용 브랜치와 같은 이름의 로컬 브랜치를 구분하고 원격 HEAD 별칭은 제외한다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-overview-remote-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (...args: string[]) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', windowsHide: true })
  git('init', '--initial-branch=main')
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty', '-m', 'base')
  const base = git('rev-parse', 'HEAD').trim()
  const remote = git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit-tree', `${base}^{tree}`, '-p', base, '-m', 'remote only').trim()
  git('update-ref', 'refs/remotes/origin/only', remote)
  git('symbolic-ref', 'refs/remotes/origin/HEAD', 'refs/remotes/origin/only')
  git('branch', 'origin/only', base)
  const overview = await inspectRepositoryOverview(root)
  assert.equal(overview.branches.filter((branch) => branch.name === 'origin/only').length, 2)
  assert.ok(overview.branches.some((branch) => branch.ref === 'refs/remotes/origin/only' && branch.kind === 'remote'))
  assert.ok(overview.branches.some((branch) => branch.ref === 'refs/heads/origin/only' && branch.kind === 'local'))
  assert.equal(overview.branches.some((branch) => branch.name === 'origin/HEAD'), false)
  assert.ok(overview.commits.some((commit) => commit.hash === remote && commit.subject === 'remote only'))
})

test('원격 갱신은 원격 전용 브랜치를 가져오고 로컬 브랜치와 작업 파일을 보존한다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-overview-fetch-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (cwd: string, ...args: string[]) => execFileSync('git', ['-C', cwd, ...args], { encoding: 'utf8', windowsHide: true })
  const remote = join(root, 'remote.git'), source = join(root, 'source'), local = join(root, 'local')
  git(root, 'init', '--bare', '--initial-branch=main', remote)
  git(root, 'init', '--initial-branch=main', source)
  git(source, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty', '-m', 'base')
  git(source, 'remote', 'add', 'origin', remote)
  git(source, 'push', '-u', 'origin', 'main')
  git(root, 'clone', remote, local)
  const head = git(local, 'rev-parse', 'HEAD')
  git(source, 'switch', '-c', 'remote-feature')
  git(source, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty', '-m', 'remote change')
  git(source, 'push', 'origin', 'remote-feature')
  await writeFile(join(local, 'working.txt'), 'keep local changes', 'utf8')
  assert.equal((await inspectRepositoryOverview(local)).branches.some((branch) => branch.name === 'origin/remote-feature'), false)
  await refreshRepositoryRemotes(local)
  const overview = await inspectRepositoryOverview(local)
  assert.ok(overview.branches.some((branch) => branch.name === 'origin/remote-feature' && branch.kind === 'remote'))
  assert.ok(overview.commits.some((commit) => commit.subject === 'remote change'))
  assert.equal(git(local, 'rev-parse', 'HEAD'), head)
  assert.equal(await readFile(join(local, 'working.txt'), 'utf8'), 'keep local changes')
  git(local, 'remote', 'set-url', 'origin', join(root, 'missing.git'))
  await assert.rejects(refreshRepositoryRemotes(local))
  assert.equal(git(local, 'rev-parse', 'HEAD'), head)
})

test('커밋 전 저장소에서도 브랜치 트리와 무시된 파일을 확인한다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-overview-unborn-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  execFileSync('git', ['-C', root, 'init', '--initial-branch=main'], { windowsHide: true })
  await writeFile(join(root, '.gitignore'), '*.log\n', 'utf8')
  await writeFile(join(root, 'new.log'), 'ignored\n', 'utf8')
  const overview = await inspectRepositoryOverview(root)
  assert.deepEqual(overview.branches, [])
  assert.deepEqual(overview.commits, [])
  assert.equal(overview.workspaces[0].branch, 'main')
  assert.equal(overview.workspaces[0].totalIgnored, 1)
  assert.match(await readDiff(root, 'new.log'), /\+ignored/)
})

test('Git 삭제 후 빈 폴더만 재시도하고 새로 생긴 파일은 보존한다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-empty-worktree-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  let attempts = 0
  await removeEmptyWorktreeDirectory(directory, async (path) => {
    if (++attempts < 3) throw Object.assign(new Error('locked'), { code: 'EPERM' })
    await rmdir(path)
  })
  assert.equal(attempts, 3)
  await removeEmptyWorktreeDirectory(directory)
  await mkdir(directory)
  await writeFile(join(directory, 'keep.txt'), '보존', 'utf8')
  await assert.rejects(removeEmptyWorktreeDirectory(directory))
  assert.equal(await readFile(join(directory, 'keep.txt'), 'utf8'), '보존')
})

test('해제되지 않는 폴더 잠금은 제한 횟수 후 오류로 반환한다', async () => {
  let attempts = 0
  await assert.rejects(removeEmptyWorktreeDirectory('/unused', async () => {
    attempts++
    throw Object.assign(new Error('locked'), { code: 'EBUSY' })
  }), /locked/)
  assert.equal(attempts, 5)
})

test('일시적인 ENOTEMPTY도 재시도하여 빈 폴더를 정리한다', async () => {
  let attempts = 0
  await removeEmptyWorktreeDirectory('/unused', async () => {
    if (++attempts < 3) throw Object.assign(new Error('not empty'), { code: 'ENOTEMPTY' })
  })
  assert.equal(attempts, 3)
})

test('Git이 남긴 기존 파일과 하위 폴더를 정리하고 외부 링크 대상은 보존한다', async (t) => {
  const root = await mkdtemp(join(tmpdir(), 'lite-worktree-remnants-'))
  t.after(() => rm(root, { recursive: true, force: true }))
  const tree = join(root, 'tree'), outside = join(root, 'outside')
  await mkdir(join(tree, 'node_modules', 'nested'), { recursive: true })
  await mkdir(outside)
  await writeFile(join(outside, 'keep.txt'), '외부 파일', 'utf8')
  await writeFile(join(tree, 'node_modules', 'nested', 'locked.bin'), '잔여 파일', 'utf8')
  await writeFile(join(tree, '.git'), 'Git이 먼저 지울 파일', 'utf8')
  await symlink(outside, join(tree, 'external'), process.platform === 'win32' ? 'junction' : 'dir')
  const captured = await captureWorktreeDirectory(tree)
  await rm(join(tree, '.git'))
  await removeCapturedWorktreeDirectory(tree, captured)
  assert.equal(await stat(tree).catch(() => null), null)
  assert.equal(await readFile(join(outside, 'keep.txt'), 'utf8'), '외부 파일')
})

test('삭제 도중 새로 생기거나 수정된 파일과 교체된 폴더는 보존한다', async (t) => {
  const root = await mkdtemp(join(tmpdir(), 'lite-worktree-preserve-'))
  t.after(() => rm(root, { recursive: true, force: true }))
  const tree = join(root, 'tree'), outside = join(root, 'outside')
  await mkdir(join(tree, 'replaced'), { recursive: true })
  await mkdir(join(tree, 'nested'))
  await mkdir(outside)
  await writeFile(join(outside, 'old.txt'), '외부 파일', 'utf8')
  await writeFile(join(tree, 'replaced', 'old.txt'), '이전 파일', 'utf8')
  await writeFile(join(tree, 'modified.txt'), '이전 내용', 'utf8')
  await writeFile(join(tree, 'nested', 'remove.txt'), '정리 대상', 'utf8')
  const captured = await captureWorktreeDirectory(tree)
  await writeFile(join(tree, 'nested', 'new.txt'), '새 파일', 'utf8')
  await writeFile(join(tree, 'modified.txt'), '수정한 내용입니다', 'utf8')
  await rm(join(tree, 'replaced'), { recursive: true })
  await symlink(outside, join(tree, 'replaced'), process.platform === 'win32' ? 'junction' : 'dir')
  await assert.rejects(removeCapturedWorktreeDirectory(tree, captured), /새로 생성되거나 변경된 파일/)
  assert.equal(await readFile(join(tree, 'nested', 'new.txt'), 'utf8'), '새 파일')
  assert.equal(await readFile(join(tree, 'modified.txt'), 'utf8'), '수정한 내용입니다')
  assert.equal(await readFile(join(outside, 'old.txt'), 'utf8'), '외부 파일')
  assert.equal(await stat(join(tree, 'nested', 'remove.txt')).catch(() => null), null)
})

test('Windows 파일 잠금으로 Git이 남긴 하위 폴더도 잠금 해제 후 정리한다', { skip: process.platform !== 'win32', timeout: 30_000 }, async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-ide-file-lock-')))
  const tree = join(root, 'worktree')
  const git = (...args: string[]) => execFileSync('git', ['-C', root, ...args], { windowsHide: true, encoding: 'utf8' })
  let child: ReturnType<typeof spawn> | undefined
  let exited: Promise<unknown> | undefined
  t.after(async () => {
    child?.kill()
    await exited
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  })
  git('init', '--initial-branch=main')
  await writeFile(join(root, '.gitignore'), 'node_modules/\n', 'utf8')
  git('add', '.')
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'fixture')
  git('worktree', 'add', '-b', 'locked-file', tree)
  await mkdir(join(tree, 'node_modules', 'nested'), { recursive: true })
  await writeFile(join(tree, 'node_modules', 'nested', 'locked.bin'), 'locked', 'utf8')
  child = spawn('powershell.exe', ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', `
    $stream = [IO.File]::Open('node_modules/nested/locked.bin', 'Open', 'Read', 'Read');
    try {
      [Console]::Out.Write('ready');
      while (Test-Path -LiteralPath '.git') { Start-Sleep -Milliseconds 10 }
      Start-Sleep -Milliseconds 600;
    } finally { $stream.Dispose() }
  `], { cwd: tree, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
  exited = once(child, 'exit')
  await Promise.race([
    once(child.stdout!, 'data'),
    exited.then(() => { throw new Error('파일 잠금 프로세스가 준비 전에 종료되었습니다.') }),
  ])
  assert.deepEqual(await removeWorktree(root, tree), {})
  assert.equal(await stat(tree).catch(() => null), null)
  assert.equal(git('branch', '--list', 'locked-file').trim(), '')
})

test('Windows cwd 잠금으로 Git 등록만 해제되어도 잠금 해제 후 빈 폴더까지 정리한다', { skip: process.platform !== 'win32' }, async () => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-ide-cwd-lock-')))
  const tree = join(root, 'worktree')
  const git = (...args: string[]) => execFileSync('git', ['-C', root, ...args], { windowsHide: true, encoding: 'utf8' })
  let child: ReturnType<typeof spawn> | undefined
  let exited: Promise<unknown> | undefined
  try {
    git('init', '--initial-branch=main')
    git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty', '-m', 'fixture')
    git('worktree', 'add', '-b', 'locked-cwd', tree)
    child = spawn(process.execPath, ['-e', `
      const fs = require('node:fs');
      process.stdout.write('ready');
      const timer = setInterval(() => {
        if (!fs.existsSync('.git')) {
          clearInterval(timer);
          setTimeout(() => process.exit(0), 600);
        }
      }, 10);
    `], { cwd: tree, windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'] })
    exited = once(child, 'exit')
    await once(child.stdout!, 'data')
    assert.deepEqual(await removeWorktree(root, tree), {})
    assert.equal(await stat(tree).catch(() => null), null)
    assert.equal(git('branch', '--list', 'locked-cwd').trim(), '')
  } finally {
    child?.kill()
    await exited
    await rm(root, { recursive: true, force: true })
  }
})

test('Git 복제는 HTTPS와 SSH 주소 및 안전한 폴더 이름을 허용한다', () => {
  for (const url of [
    'https://github.com/owner/repo.git',
    'git@github.com:owner/repo.git',
    'ssh://git@example.com/owner/repo.git',
  ]) {
    assert.doesNotThrow(() => validateCloneInput(url, '한글 project'))
  }
})

test('새 Worktree는 선택한 로컬·원격 기준 commit에서 시작하고 잘못된 ref를 거부한다', async () => {
  const root = await realpath(
    await mkdtemp(join(tmpdir(), 'lite-ide-base-ref-')),
  )
  const git = (...args: string[]) =>
    execFileSync('git', ['-C', root, ...args], {
      encoding: 'utf8',
      windowsHide: true,
    })
  const commit = () =>
    git(
      '-c',
      'user.name=Test',
      '-c',
      'user.email=test@example.invalid',
      'commit',
      '-am',
      'fixture',
    )
  try {
    git('init', '--initial-branch=main')
    await writeFile(join(root, 'file.txt'), 'base\n', 'utf8')
    git('add', '.')
    commit()
    const base = git('rev-parse', 'HEAD').trim()
    await assert.rejects(requireLinkedWorktree(root), /전용 Worktree/)
    git('branch', 'base')
    const remote = join(root, 'remote.git')
    git('init', '--bare', remote)
    git('remote', 'add', 'origin', remote)
    git('push', 'origin', 'base')
    git('symbolic-ref', 'refs/remotes/origin/HEAD', 'refs/remotes/origin/base')
    git('tag', 'v1')
    await writeFile(join(root, 'file.txt'), 'newer\n', 'utf8')
    commit()
    const head = git('rev-parse', 'HEAD').trim()
    await writeFile(join(root, 'file.txt'), 'unsaved\n', 'utf8')
    const refs = await listBranches(root)
    assert.ok(refs.includes('refs/heads/base'))
    assert.ok(refs.includes('refs/remotes/origin/base'))
    assert.equal(refs.includes('refs/remotes/origin/HEAD'), false)
    for (const [index, ref] of [
      'refs/heads/base',
      'refs/remotes/origin/base',
    ].entries()) {
      const tree = await createWorktree(root, `feature/base-${index}`, ref)
      await requireLinkedWorktree(tree.path)
      assert.equal(
        execFileSync('git', ['-C', tree.path, 'rev-parse', 'HEAD'], {
          encoding: 'utf8',
          windowsHide: true,
        }).trim(),
        base,
      )
      await removeWorktree(root, tree.path)
    }
    for (const ref of [
      '--detach',
      'missing',
      'refs/heads/missing',
      'refs/tags/v1',
      'HEAD~1',
      base,
    ])
      await assert.rejects(
        createWorktree(root, 'feature/rejected', ref),
        /기준 브랜치/,
      )
    assert.equal(git('branch', '--list', 'feature/rejected').trim(), '')
    assert.equal(git('rev-parse', 'HEAD').trim(), head)
    assert.equal(await readFile(join(root, 'file.txt'), 'utf8'), 'unsaved\n')
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

test('Worktree 생성마다 원격을 갱신하고 추적·원격·HEAD 기준의 최신 commit을 사용한다', async () => {
  const fixture = await realpath(await mkdtemp(join(tmpdir(), 'lite-ide-latest-base-')))
  const remote = join(fixture, 'remote.git')
  const seed = join(fixture, 'seed')
  const project = join(fixture, 'project')
  const git = (directory: string, ...args: string[]) =>
    execFileSync('git', ['-C', directory, ...args], {
      encoding: 'utf8', windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
    }).trim()
  const advanceRemote = async (content: string) => {
    await writeFile(join(seed, 'file.txt'), content, 'utf8')
    git(seed, 'add', '.')
    git(seed, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
      'commit', '-m', content)
    git(seed, 'push', 'origin', 'main')
    return git(seed, 'rev-parse', 'HEAD')
  }
  try {
    git(fixture, 'init', '--bare', '--initial-branch=main', remote)
    git(fixture, 'init', '--initial-branch=main', seed)
    git(seed, 'remote', 'add', 'origin', remote)
    const original = await advanceRemote('original\n')
    git(fixture, 'clone', remote, project)
    // 로컬 이름과 추적 대상 이름이 달라도 추적 대상을 우선합니다.
    git(project, 'branch', '-m', 'local-main')
    await writeFile(join(project, 'file.txt'), '로컬 미커밋 변경\n', 'utf8')
    for (const [index, ref] of ['HEAD', 'refs/heads/local-main', 'refs/remotes/origin/main'].entries()) {
      const latest = await advanceRemote(`latest-${index}\n`)
      assert.notEqual(git(project, 'rev-parse', 'refs/remotes/origin/main'), latest)
      const tree = await createWorktree(project, `feature/latest-${index}`, ref)
      assert.equal(git(tree.path, 'rev-parse', 'HEAD'), latest)
      assert.equal((await readFile(join(tree.path, 'file.txt'), 'utf8')).replace(/\r\n/g, '\n'), `latest-${index}\n`)
    }
    // 추적 설정이 없는 로컬 브랜치도 origin의 같은 이름 브랜치를 확인합니다.
    git(project, 'branch', '--no-track', 'main', original)
    const latest = await advanceRemote('without-upstream\n')
    const tree = await createWorktree(project, 'feature/without-upstream', 'refs/heads/main')
    assert.equal(git(tree.path, 'rev-parse', 'HEAD'), latest)
    assert.equal(git(project, 'rev-parse', 'HEAD'), original)
    assert.equal(git(project, 'rev-parse', 'refs/heads/main'), original)
    assert.equal(await readFile(join(project, 'file.txt'), 'utf8'), '로컬 미커밋 변경\n')

    git(seed, 'push', 'origin', 'main:obsolete')
    git(project, 'fetch', 'origin')
    git(project, 'branch', '--track', 'obsolete', 'origin/obsolete')
    git(seed, 'push', 'origin', '--delete', 'obsolete')
    for (const ref of ['refs/remotes/origin/obsolete', 'refs/heads/obsolete']) {
      await assert.rejects(createWorktree(project, 'feature/deleted', ref), /기준 브랜치/)
      assert.equal(git(project, 'branch', '--list', 'feature/deleted'), '')
    }

    // 원격에서 이력이 되돌아가도 갱신된 원격 commit을 기준으로 생성합니다.
    git(seed, 'push', '--force', 'origin', `${original}:main`)
    const rewound = await createWorktree(project, 'feature/rewound')
    assert.equal(git(rewound.path, 'rev-parse', 'HEAD'), original)

    git(project, 'remote', 'rename', 'origin', 'upstream')
    const soleRemote = await createWorktree(project, 'feature/sole-remote', 'refs/heads/main')
    assert.equal(git(soleRemote.path, 'rev-parse', 'HEAD'), original)
    git(project, 'remote', 'add', 'backup', remote)
    await assert.rejects(
      createWorktree(project, 'feature/ambiguous', 'refs/heads/main'),
      /원격 브랜치가 여러 개/,
    )
    assert.equal(git(project, 'branch', '--list', 'feature/ambiguous'), '')
    // 여러 원격이 있어도 명시한 추적 대상은 그대로 사용합니다.
    const tracked = await createWorktree(project, 'feature/tracked')
    assert.equal(git(tracked.path, 'rev-parse', 'HEAD'), original)

    const beforeFailure = git(project, 'worktree', 'list', '--porcelain')
    git(project, 'remote', 'set-url', 'upstream', join(fixture, 'missing.git'))
    await assert.rejects(createWorktree(project, 'feature/offline'), /최신 형상을 가져오지 못했습니다/)
    assert.equal(git(project, 'branch', '--list', 'feature/offline'), '')
    assert.equal(git(project, 'worktree', 'list', '--porcelain'), beforeFailure)
  } finally {
    await rm(fixture, { recursive: true, force: true })
  }
})

test('Git 복제의 옵션 주입, 외부 명령 프로토콜, 경로 이탈, 인증 정보 저장을 차단한다', () => {
  for (const url of [
    '--upload-pack=evil',
    'ext::command',
    'file:///tmp/repo',
    'https://token@example.com/repo',
    'ssh://git:secret@example.com/repo',
    'https://example.com/repo\n',
  ]) {
    assert.throws(() => validateCloneInput(url, 'repo'))
  }
  for (const name of [
    '..',
    '../outside',
    'nested/repo',
    'nested\\repo',
    'CON',
    'repo.',
    'repo ',
  ]) {
    assert.throws(() => validateCloneInput('https://example.com/repo', name))
  }
})

test('변경 파일의 한글과 공백 및 이름 변경 경로를 보존한다', () => {
  assert.deepEqual(
    parseStatus(
      ' M src/한글 파일.ts\0R  new name.ts\0old name.ts\0?? notes.txt\0',
    ),
    [
      { path: 'src/한글 파일.ts', status: ' M' },
      { path: 'new name.ts', status: 'R ' },
      { path: 'notes.txt', status: '??' },
    ],
  )
})

test('Worktree의 공백 포함 경로와 브랜치를 읽는다', () => {
  assert.deepEqual(
    parseWorktrees(
      'worktree C:/Projects/my app\0HEAD abc\0branch refs/heads/main\0\0worktree C:/Projects/feature\0HEAD def\0detached\0\0',
    ),
    [
      { path: 'C:/Projects/my app', branch: 'main' },
      { path: 'C:/Projects/feature', branch: 'Detached HEAD' },
    ],
  )
})

test('변경 사항이 없으면 빈 목록을 반환한다', () => {
  assert.deepEqual(parseStatus(''), [])
  assert.deepEqual(parseWorktrees(''), [])
})

test('중첩된 추적하지 않는 파일은 폴더 요약 대신 실제 파일 경로로 조회한다', async () => {
  const root = await mkdtemp(join(tmpdir(), 'lite-ide-nested-files-'))
  try {
    execFileSync('git', ['-C', root, 'init', '--initial-branch=main'], { windowsHide: true })
    await mkdir(join(root, 'src', 'nested'), { recursive: true })
    await writeFile(join(root, 'src', 'nested', '한글.ts'), 'nested\n', 'utf8')
    const snapshot = await inspectRepository(root)
    assert.deepEqual(snapshot.changes, [{ path: 'src/nested/한글.ts', status: '??' }])
    assert.equal(snapshot.totalChanges, 1)
  } finally { await rm(root, { recursive: true, force: true }) }
})

test('구버전 Git의 줄바꿈 형식에서도 한글 경로를 읽는다', () => {
  assert.deepEqual(
    parseWorktrees(
      'worktree C:/Projects/한글 project\nHEAD abc\nbranch refs/heads/main\n\n',
    ),
    [{ path: 'C:/Projects/한글 project', branch: 'main' }],
  )
})

test('Worktree 삭제는 경로·변경 파일·잠금을 보호하고 무시 파일과 연결 브랜치를 삭제한다', async () => {
  const directory = await realpath(
    await mkdtemp(join(tmpdir(), 'lite-ide-git-delete-')),
  )
  const git = (cwd: string, ...args: string[]) =>
    execFileSync('git', ['-C', cwd, ...args], {
      windowsHide: true,
      encoding: 'utf8',
    })
  const initialize = async (cwd: string) => {
    git(cwd, 'init', '--initial-branch=main')
    await writeFile(join(cwd, '.gitignore'), '.env\n', 'utf8')
    await writeFile(join(cwd, 'hello.txt'), 'hello\n', 'utf8')
    git(cwd, 'add', '.')
    git(
      cwd,
      '-c',
      'user.name=Test',
      '-c',
      'user.email=test@example.invalid',
      'commit',
      '-m',
      'fixture',
    )
  }
  await initialize(directory)
  const tree = await createWorktree(directory, 'feature/delete-test')
  const other = await realpath(
    await mkdtemp(join(tmpdir(), 'lite-ide-other-git-')),
  )
  await initialize(other)
  try {
    await assert.rejects(removeWorktree(directory, directory), /기본 작업 공간/)
    await assert.rejects(removeWorktree(directory, other), /등록된 Worktree/)
    await assert.rejects(
      removeWorktree(directory, tree.path, [tree.path]),
      /별도로 연 프로젝트/,
    )
    await writeFile(join(tree.path, 'hello.txt'), 'changed\n', 'utf8')
    await assert.rejects(removeWorktree(directory, tree.path), /변경 파일/)
    git(tree.path, 'checkout', '--', 'hello.txt')
    for (const name of ['untracked.txt']) {
      await writeFile(join(tree.path, name), '보존할 데이터\n', 'utf8')
      await assert.rejects(removeWorktree(directory, tree.path), /변경 파일/)
      assert.ok(await stat(join(tree.path, name)))
      await rm(join(tree.path, name))
    }
    git(directory, 'worktree', 'lock', tree.path)
    await assert.rejects(removeWorktree(directory, tree.path))
    git(directory, 'worktree', 'unlock', tree.path)
    await writeFile(
      join(tree.path, '.env'),
      'Worktree와 함께 삭제할 무시 파일',
      'utf8',
    )
    await removeWorktree(directory, tree.path)
    assert.equal(await stat(tree.path).catch(() => null), null)
    assert.equal(
      git(directory, 'branch', '--list', 'feature/delete-test').trim(),
      '',
    )
    const discard = await createWorktree(directory, 'feature/confirmed-delete')
    await writeFile(join(discard.path, 'hello.txt'), '수정한 파일\n', 'utf8')
    await writeFile(
      join(discard.path, '새 파일.txt'),
      '추적하지 않는 파일\n',
      'utf8',
    )
    await writeFile(join(discard.path, '.env'), '무시된 파일\n', 'utf8')
    await assert.rejects(removeWorktree(directory, discard.path), /변경 파일/)
    await assert.rejects(
      removeWorktree(directory, directory, [], true),
      /기본 작업 공간/,
    )
    await assert.rejects(
      removeWorktree(directory, discard.path, [discard.path], true),
      /별도로 연 프로젝트/,
    )
    git(directory, 'worktree', 'lock', discard.path)
    await assert.rejects(removeWorktree(directory, discard.path, [], true))
    assert.equal(
      await readFile(join(discard.path, '새 파일.txt'), 'utf8'),
      '추적하지 않는 파일\n',
    )
    git(directory, 'worktree', 'unlock', discard.path)
    await removeWorktree(directory, discard.path, [], true)
    assert.equal(await stat(discard.path).catch(() => null), null)
    assert.equal(git(directory, 'branch', '--list', discard.branch).trim(), '')
    assert.equal(
      await readFile(join(directory, 'hello.txt'), 'utf8'),
      'hello\n',
    )
  } finally {
    // mkdtemp로 생성한 테스트 전용 폴더만 정리합니다.
    await rm(directory, { recursive: true, force: true })
    await rm(other, { recursive: true, force: true })
  }
})

test('연결된 미병합 로컬 브랜치를 삭제하고 detached·공유 브랜치·삭제 부분 실패를 처리한다', async () => {
  const root = await realpath(
    await mkdtemp(join(tmpdir(), 'lite-ide-delete-branch-')),
  )
  const git = (cwd: string, ...args: string[]) =>
    execFileSync('git', ['-C', cwd, ...args], {
      windowsHide: true,
      encoding: 'utf8',
    })
  try {
    git(root, 'init', '--initial-branch=main')
    await writeFile(join(root, 'file.txt'), 'base', 'utf8')
    git(root, 'add', '.')
    git(
      root,
      '-c',
      'user.name=Test',
      '-c',
      'user.email=test@example.invalid',
      'commit',
      '-m',
      'base',
    )
    git(root, 'branch', 'keep')
    const unmerged = join(root, 'unmerged')
    git(root, 'worktree', 'add', '-b', 'feature/unmerged', unmerged)
    await writeFile(join(unmerged, 'file.txt'), 'unmerged commit', 'utf8')
    git(
      unmerged,
      '-c',
      'user.name=Test',
      '-c',
      'user.email=test@example.invalid',
      'commit',
      '-am',
      'unmerged',
    )
    const commit = git(unmerged, 'rev-parse', 'HEAD').trim()
    git(root, 'update-ref', 'refs/remotes/origin/feature/unmerged', commit)
    assert.deepEqual(await removeWorktree(root, unmerged), {})
    assert.equal(await stat(unmerged).catch(() => null), null)
    assert.equal(git(root, 'branch', '--list', 'feature/unmerged').trim(), '')
    assert.equal(
      git(root, 'rev-parse', 'refs/remotes/origin/feature/unmerged').trim(),
      commit,
    )
    assert.match(git(root, 'branch', '--list', 'main', 'keep'), /main/)

    const detached = join(root, 'detached')
    git(root, 'worktree', 'add', '--detach', detached, 'HEAD')
    assert.deepEqual(await removeWorktree(root, detached), {})
    assert.equal(await stat(detached).catch(() => null), null)
    assert.match(git(root, 'branch', '--list', 'keep'), /keep/)

    const shared = join(root, 'shared'),
      other = join(root, 'shared-other')
    git(root, 'worktree', 'add', '-b', 'feature/shared', shared)
    git(root, 'worktree', 'add', '--force', other, 'feature/shared')
    await assert.rejects(removeWorktree(root, shared), /다른 Worktree/)
    assert.ok(await stat(shared))
    assert.ok(await stat(other))
    assert.match(
      git(root, 'branch', '--list', 'feature/shared'),
      /feature\/shared/,
    )
    git(root, 'worktree', 'remove', '--', other)
    await removeWorktree(root, shared)

    const partial = join(root, 'partial')
    git(root, 'worktree', 'add', '-b', 'feature/partial', partial)
    const lock = join(root, '.git', 'refs', 'heads', 'feature', 'partial.lock')
    await writeFile(lock, '', 'utf8')
    const result = await removeWorktree(root, partial)
    assert.match(
      result.warning ?? '',
      /폴더는 삭제되었지만 로컬 브랜치 feature\/partial/,
    )
    assert.equal(await stat(partial).catch(() => null), null)
    assert.match(
      git(root, 'branch', '--list', 'feature/partial'),
      /feature\/partial/,
    )
    await rm(lock)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

test('브랜치 변경 후 실제 브랜치를 삭제하고 Git 연결이 끊어진 작업은 파일·브랜치를 보존한다', async () => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-worktree-recovery-')))
  const git = (cwd: string, ...args: string[]) => execFileSync('git', ['-C', cwd, ...args], {
    encoding: 'utf8', windowsHide: true,
  })
  try {
    git(root, 'init', '--initial-branch=main')
    await writeFile(join(root, 'file.txt'), 'base', 'utf8')
    git(root, 'add', '.')
    git(root, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'base')
    const tree = join(root, 'switched')
    git(root, 'worktree', 'add', '-b', 'task/original', tree)
    git(tree, 'switch', '-c', 'dev')
    assert.deepEqual(await inspectWorktreeDeletion(root, tree), {
      localOnly: false, branch: 'dev', totalChanges: 0,
    })
    await assert.rejects(removeWorktree(root, tree, [], true, true), /다시 연결/)
    await removeWorktree(root, tree)
    assert.equal(git(root, 'branch', '--list', 'dev').trim(), '')
    assert.match(git(root, 'branch', '--list', 'task/original'), /task\/original/)

    // Git 등록과 .git이 모두 사라진 상태에서도 로컬 기록 정리를 재시도할 수 있습니다.
    await mkdir(tree)
    await writeFile(join(tree, 'keep.txt'), '남은 파일', 'utf8')
    await assert.rejects(requireLinkedWorktree(tree), /Git 연결이 끊어/)
    assert.equal((await inspectRepository(tree)).isGitRepository, false)
    assert.deepEqual(await inspectWorktreeDeletion(root, tree), {
      localOnly: true, branch: null, totalChanges: 0,
    })
    await assert.rejects(removeWorktree(root, tree), /등록된 Worktree/)
    assert.match((await removeWorktree(root, tree, [], false, true)).warning ?? '', /로컬 기록만/)
    assert.equal(await readFile(join(tree, 'keep.txt'), 'utf8'), '남은 파일')
    assert.match(git(root, 'branch', '--list', 'task/original'), /task\/original/)
    await assert.rejects(removeWorktree(root, root, [root], false, true), /기본 작업 공간/)
    await rm(tree, { recursive: true })
    await assert.rejects(requireLinkedWorktree(tree), /Git 연결이 끊어/)
    assert.equal((await inspectWorktreeDeletion(root, tree)).localOnly, true)
    await removeWorktree(root, tree, [], false, true)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})


test('대괄호 파일의 diff는 해당 파일만 표시하고 점 두 개로 시작하는 새 파일도 읽는다', async (t) => {
  const root = await mkdtemp(join(tmpdir(), 'lite-literal-diff-'))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (...args: string[]) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', windowsHide: true })
  git('init', '--initial-branch=main')
  for (const file of ['file[1].txt', 'file1.txt']) await writeFile(join(root, file), 'before', 'utf8')
  git('add', '.')
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'fixture')
  for (const file of ['file[1].txt', 'file1.txt']) await writeFile(join(root, file), 'after', 'utf8')
  const diff = await readDiff(root, 'file[1].txt')
  assert.match(diff, /file\[1\]\.txt/)
  assert.equal(diff.includes('file1.txt'), false)
  await writeFile(join(root, '..notes'), 'notes', 'utf8')
  assert.match(await readDiff(root, '..notes'), /\+notes/)
})

test('Worktree checkout 훅 실패와 시간 초과는 이번 폴더와 브랜치를 정리한다', async (t) => {
  const parent = await mkdtemp(join(tmpdir(), 'lite-worktree-rollback-'))
  const root = join(parent, 'repo')
  await mkdir(root)
  t.after(() => rm(parent, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }))
  const git = (...args: string[]) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', windowsHide: true })
  git('init', '--initial-branch=main')
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '--allow-empty', '-m', 'fixture')
  const hook = join(root, '.git', 'hooks', 'post-checkout')
  for (const [content, timeout] of [['#!/bin/sh\nexit 1\n', 5000], ['#!/bin/sh\nsleep 2\n', 500]] as const) {
    await writeFile(hook, content, { encoding: 'utf8', mode: 0o755 })
    await assert.rejects(createWorktree(root, 'feature/retry', 'HEAD', timeout))
    assert.equal((await inspectRepository(root)).worktrees.length, 1)
    assert.equal(git('branch', '--list', 'feature/retry').trim(), '')
  }
  await rm(hook)
  const tree = await createWorktree(root, 'feature/retry')
  await removeWorktree(root, tree.path)
})

test('무시된 서브 레포는 실제 변경만 나열하고 해당 HEAD로 diff를 읽는다', async (t) => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'lite-sub-repos-')))
  t.after(() => rm(root, { recursive: true, force: true }))
  const git = (cwd: string, ...args: string[]) => execFileSync('git', ['-C', cwd, ...args], { encoding: 'utf8' })
  git(root, 'init')
  await writeFile(join(root, '.gitignore'), 'repos/\ncache/\n')
  await mkdir(join(root, 'cache'))
  await writeFile(join(root, 'cache', 'ignored.txt'), 'ignored')
  const child = join(root, 'repos', 'navi-back')
  await mkdir(child, { recursive: true })
  git(child, 'init')
  for (const file of ['modified.txt', 'deleted.txt', 'clean.txt']) await writeFile(join(child, file), 'before\n')
  await mkdir(join(child, 'removed'))
  await writeFile(join(child, 'removed', 'deep.txt'), 'deleted directory\n')
  git(child, 'add', '.')
  git(child, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'base')
  await writeFile(join(child, 'modified.txt'), 'after\n')
  await rm(join(child, 'deleted.txt'))
  await rm(join(child, 'removed'), { recursive: true })
  await writeFile(join(child, 'new.txt'), 'new\n')
  const repos = await readSubRepositories(root)
  assert.equal(repos.length, 1)
  assert.equal(repos[0].path, 'repos/navi-back')
  assert.equal(repos[0].totalChanges, 4)
  assert.equal(repos[0].changes.some((file) => file.path.endsWith('clean.txt')), false)
  assert.match(await readDiff(root, 'repos/navi-back/modified.txt'), /-before\n\+after/)
  assert.match(await readDiff(root, 'repos/navi-back/deleted.txt'), /-before/)
  assert.match(await readDiff(root, 'repos/navi-back/removed/deep.txt'), /-deleted directory/)
  assert.match(await readDiff(root, 'repos/navi-back/new.txt'), /\+new/)
})
