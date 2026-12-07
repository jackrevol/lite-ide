import assert from 'node:assert/strict'
import { test } from 'node:test'
import { mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises'
import { join } from 'node:path'
import { tmpdir } from 'node:os'
import { AgentService } from './agent-service.ts'
import type { AgentSession } from '../shared/types.ts'

test('브라우저 MCP 설정을 새 대화의 백그라운드 서버에 전달하고 기존 턴은 유지한다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-agent-browser-'))
  const config = { 'mcp_servers.lite_ide_browser': { command: '/runtime with spaces', args: ['--browser', 'chrome'], enabled: true } }
  const service = new AgentService(join(directory, 'sessions.json'), () => {}, undefined, undefined, undefined,
    async (workspace) => { assert.equal(workspace, directory); return config })
  t.after(async () => { await service.close(); await rm(directory, { recursive: true, force: true }) })
  const calls: { method: string; params: Record<string, unknown> }[] = []
  service.client.start = async () => {}
  service.client.request = async <T>(method: string, params: Record<string, unknown>) => {
    calls.push({ method, params })
    return (method === 'thread/start' ? { thread: { id: 'browser-thread' } } : { turn: { id: 'turn' } }) as T
  }
  const input = { sessionId: 'session', workspace: directory, text: '화면 확인' }
  await service.send(input)
  assert.deepEqual(calls[0], { method: 'thread/start', params: {
    cwd: directory, model: null, sandbox: 'danger-full-access', approvalPolicy: 'never', approvalsReviewer: 'user', config,
  } })
  service.client.onMessage({ method: 'turn/completed', params: { threadId: 'browser-thread', turn: { id: 'turn', status: 'completed', completedAt: 1_700_000_000 } } })
  assert.equal((await service.all())[0].finishedAt, 1_700_000_000_000)
  await service.send({ ...input, text: '이어서 확인' })
  assert.equal((await service.all())[0].finishedAt, undefined)
  assert.deepEqual(calls.map((call) => call.method), ['thread/start', 'turn/start', 'turn/start'])
})

test('새 대화는 업데이트 완료 후 시작하고 기존 대화의 후속 입력은 업데이트하지 않는다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-agent-update-'))
  const calls: string[] = []
  let finish!: () => void
  let entered!: () => void
  const preparing = new Promise<void>((resolve) => { entered = resolve })
  const updating = new Promise<void>((resolve) => { finish = resolve })
  const service = new AgentService(join(directory, 'sessions.json'), () => {}, undefined, undefined,
    async () => { calls.push('update'); entered(); await updating })
  t.after(async () => { await service.close(); await rm(directory, { recursive: true, force: true }) })
  service.client.start = async () => { calls.push('connect') }
  service.client.request = async <T>(method: string) => {
    calls.push(method)
    return (method === 'thread/start' ? { thread: { id: 'thread' } } : { turn: { id: 'turn' } }) as T
  }
  const input = { sessionId: 'session', workspace: directory, text: '새 작업' }
  const sending = service.send(input)
  await preparing
  assert.deepEqual(calls, ['update'])
  finish()
  await sending
  assert.deepEqual(calls, ['update', 'connect', 'thread/start', 'turn/start'])
  service.client.onMessage({ method: 'turn/completed', params: { threadId: 'thread', turn: { id: 'turn', status: 'completed' } } })
  await service.send({ ...input, text: '이어서 작업' })
  assert.equal(calls.filter((call) => call === 'update').length, 1)
})

test('업데이트를 기다리다 앱이 종료되면 Codex 연결을 다시 시작하지 않는다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-agent-update-close-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  let finish!: () => void
  let entered!: () => void
  const preparing = new Promise<void>((resolve) => { entered = resolve })
  const updating = new Promise<void>((resolve) => { finish = resolve })
  const service = new AgentService(join(directory, 'sessions.json'), () => {}, undefined, undefined,
    async () => { entered(); await updating })
  service.client.start = async () => { assert.fail('종료 후 연결하면 안 됩니다.') }
  const sending = service.send({ sessionId: 'session', workspace: directory, text: '새 작업' })
  const rejected = assert.rejects(sending, /앱이 종료 중/)
  await preparing
  await service.close()
  finish()
  await rejected
  await service.close()
})

test('Worktree 삭제는 UI에 없는 daemon 세션과 하위 cwd·자식을 종료하고 다른 작업은 보존한다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-release-'))
  const service = new AgentService(join(directory, 'sessions.json'), () => {})
  t.after(async () => { await service.close(); await rm(directory, { recursive: true, force: true }) })
  const workspace = join(directory, 'target')
  const threads = new Map([
    ['child', { id: 'child', cwd: join(directory, 'elsewhere'), parentThreadId: 'root' }],
    ['root', { id: 'root', cwd: workspace }],
    ['nested', { id: 'nested', cwd: join(workspace, 'nested') }],
    ['other', { id: 'other', cwd: workspace + '-other' }],
  ])
  const archived: string[] = []
  const cleaned: string[] = []
  service.client.start = async () => {}
  service.client.request = async <T>(method: string, params: Record<string, unknown>) => {
    if (method === 'thread/loaded/list') {
      const ids = [...threads.keys()]
      return (params.cursor ? { data: ids.slice(1) } : { data: ids.slice(0, 1), nextCursor: ids.length > 1 ? 'next' : null }) as T
    }
    const id = String(params.threadId)
    if (method === 'thread/read') return { thread: threads.get(id) } as T
    if (method === 'thread/backgroundTerminals/clean') {
      cleaned.push(id)
      return {} as T
    }
    assert.equal(method, 'thread/archive')
    assert.ok(cleaned.includes(id))
    archived.push(id)
    threads.delete(id)
    if (id === 'root') threads.delete('child')
    return {} as T
  }
  await assert.rejects(service.releaseWorkspaceResources(workspace), /삭제 중에만/)
  await service.removeWorkspace(workspace, async () => {
    await service.releaseWorkspaceResources(workspace)
    assert.deepEqual(archived, ['root', 'nested'])
    assert.deepEqual(cleaned, ['root', 'nested'])
    assert.deepEqual([...threads.keys()], ['other'])
  })
})

test('저장 기록이 없는 세션이 daemon에서 사라졌으면 Worktree 삭제를 이어간다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-release-missing-rollout-'))
  const workspace = join(directory, 'target')
  const file = join(directory, 'sessions.json')
  await writeFile(file, JSON.stringify([{
    id: 'session', threadId: 'target-thread', workspace, title: '작업',
    status: 'completed', messages: [], requests: [], updatedAt: Date.now(),
  }]), 'utf8')
  const service = new AgentService(file, () => {})
  t.after(async () => { await service.close(); await rm(directory, { recursive: true, force: true }) })
  const threads = new Map([
    ['closing', { id: 'closing', cwd: directory }],
    ['target-thread', { id: 'target-thread', cwd: workspace }],
    ['other', { id: 'other', cwd: directory }],
  ])
  const cleaned: string[] = []
  service.client.start = async () => {}
  service.client.request = async <T>(method: string, params: Record<string, unknown>) => {
    if (method === 'thread/loaded/list') return { data: [...threads.keys()] } as T
    const id = String(params.threadId)
    if (method === 'thread/read') {
      if (id !== 'closing') return { thread: threads.get(id) } as T
      threads.delete(id)
      throw new Error(`thread not loaded: ${id}`)
    }
    if (method === 'thread/backgroundTerminals/clean') {
      cleaned.push(id)
      return {} as T
    }
    assert.equal(method, 'thread/archive')
    assert.equal(id, 'target-thread')
    threads.delete(id)
    throw new Error(`no rollout found for thread id ${id}`)
  }
  let removed = false
  await service.removeWorkspace(workspace, async () => {
    await service.releaseWorkspaceResources(workspace)
    removed = true
  })
  assert.equal(removed, true)
  assert.deepEqual(cleaned, ['target-thread'])
  assert.deepEqual([...threads.keys()], ['other'])
  assert.deepEqual((await service.all()), [])
  assert.deepEqual(JSON.parse(await readFile(file, 'utf8')).removalIntents, [])
})

test('daemon 종료 실패나 종료 후 남은 세션은 Git 삭제를 막고 로컬 기록을 보존한다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-release-failure-'))
  const file = join(directory, 'sessions.json')
  await writeFile(file, JSON.stringify([{
    id: 'session', threadId: 'thread', workspace: directory, title: '작업',
    status: 'completed', messages: [], requests: [], updatedAt: Date.now(),
  }]), 'utf8')
  const service = new AgentService(file, () => {})
  t.after(async () => { await service.close(); await rm(directory, { recursive: true, force: true }) })
  service.client.start = async () => {}
  for (const failure of ['clean', 'archive', 'missingRolloutStillLoaded', 'stillLoaded', 'invalidList']) {
    service.client.request = async <T>(method: string) => {
      if (method === 'thread/loaded/list') return (failure === 'invalidList' ? {} : { data: ['thread'] }) as T
      if (method === 'thread/read') return { thread: { id: 'thread', cwd: directory } } as T
      if (method === 'thread/backgroundTerminals/clean' && failure === 'clean') throw new Error('터미널 종료 실패')
      if (method === 'thread/archive' && failure === 'archive') throw new Error('세션 종료 실패')
      if (method === 'thread/archive' && failure === 'missingRolloutStillLoaded') throw new Error('no rollout found for thread id thread')
      return {} as T
    }
    let removed = false
    await assert.rejects(service.removeWorkspace(directory, async () => {
      await service.releaseWorkspaceResources(directory)
      removed = true
    }))
    assert.equal(removed, false)
    assert.equal((await service.all()).length, 1)
    assert.deepEqual(JSON.parse(await readFile(file, 'utf8')).removalIntents, [])
  }
})

for (const source of ['vscode', 'future-source']) test(`${source} 유형을 제한하지 않고 기존 대화를 복원한다`, async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-daemon-source-'))
  const service = new AgentService(join(directory, 'sessions.json'), () => {})
  t.after(async () => { await service.close(); await rm(directory, { recursive: true, force: true }) })
  service.client.start = async () => {}
  const root = {
    id: 'daemon-thread', source, cwd: directory, updatedAt: 100,
    status: { type: 'idle' },
    turns: [{ id: 'saved-turn', status: 'completed', items: [
      { id: 'saved-answer', type: 'agentMessage', text: '업데이트 전 대화' },
    ] }],
  }
  service.client.request = async <T>(method: string, params: Record<string, unknown>) => {
    if (method === 'thread/read') return { thread: root } as T
    assert.equal(method, 'thread/list')
    if (params.ancestorThreadId) return { data: [] } as T
    assert.equal(params.sourceKinds, undefined)
    if (!params.cursor) return { data: [
      { ...root, id: 'other-workspace', cwd: join(directory, 'other') },
      { ...root, id: 'child', parentThreadId: root.id },
    ], nextCursor: 'page-two' } as T
    return { data: [root], nextCursor: null } as T
  }
  assert.equal(await service.latestWorkspaceThread(directory), root.id)
  await service.observeWorkspace(directory)
  const sessions = await service.all()
  assert.equal(sessions.length, 1)
  assert.equal(sessions[0].threadId, root.id)
  assert.equal(sessions[0].messages[0].text, '업데이트 전 대화')
  assert.equal(sessions[0].canAcceptDirectInput, false)
  service.client.request = async <T>() => ({ data: [] }) as T
  assert.equal(await service.latestWorkspaceThread(directory), undefined)
})

test('재시작 후 실행 중인 세션을 다시 구독하고 요청을 재전송하지 않는다', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-reconnect-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const file = join(directory, 'sessions.json')
  await writeFile(file, JSON.stringify([{
    id: 'running', workspace: directory, title: '진행 중인 작업',
    threadId: 'same-thread', status: 'running', messages: [], requests: [], updatedAt: Date.now(),
  }]), 'utf8')
  const service = new AgentService(file, () => {})
  const methods: string[] = []
  service.client.start = async () => {}
  service.client.request = async (method, params) => {
    methods.push(method)
    assert.equal(params.threadId, 'same-thread')
    return { thread: {
      id: 'same-thread', status: { type: 'active', activeFlags: [] },
      turns: [{ id: 'same-turn', status: 'inProgress', items: [] }],
    } } as never
  }
  try {
    await service.reconnectSessions()
    const [session] = await service.all()
    assert.equal(session.status, 'running')
    assert.equal(session.turnId, 'same-turn')
    assert.deepEqual(methods, ['thread/resume'])
    service.client.onMessage({ method: 'turn/completed', params: {
      threadId: 'same-thread', turn: { id: 'same-turn', status: 'completed' },
    } })
    assert.equal((await service.all())[0].status, 'completed')
  } finally { await service.close() }
})

test('동일 Worktree에는 새로운 독립 작업을 중복 연결할 수 없다', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-single-task-'))
  const file = join(directory, 'sessions.json')
  await writeFile(
    file,
    JSON.stringify([
      {
        id: 'existing',
        workspace: directory,
        title: '기존 작업',
        status: 'completed',
        messages: [],
        requests: [],
        updatedAt: Date.now(),
      },
    ]),
    'utf8',
  )
  const service = new AgentService(file, () => {})
  try {
    await assert.rejects(
      service.send({
        sessionId: 'duplicate',
        workspace: directory,
        text: '새 요청',
      }),
      /연결된 기존 작업/,
    )
    assert.equal((await service.all()).length, 1)
  } finally {
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})

test('Worktree 삭제 잠금은 동시 시작을 차단하고 삭제한 대화를 영속 제거한다', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-session-delete-'))
  const file = join(directory, 'sessions.json')
  const session: AgentSession = {
    id: 'saved-session',
    workspace: directory,
    title: '보존된 이름',
    status: 'completed',
    messages: [],
    requests: [],
    updatedAt: Date.now(),
  }
  await writeFile(file, JSON.stringify([session]), 'utf8')
  const service = new AgentService(file, () => {})
  let release!: () => void
  let entered!: () => void
  const started = new Promise<void>((resolve) => {
    entered = resolve
  })
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  try {
    await service.all()
    const alias =
      process.platform === 'win32' ? directory.toUpperCase() : directory
    const removing = service.removeWorkspace(alias, async () => {
      entered()
      await gate
      return { warning: '연결된 로컬 브랜치 삭제 실패' }
    })
    await started
    await assert.rejects(
      service.send({
        sessionId: 'new-session',
        workspace: directory,
        text: '실행 요청',
      }),
      /삭제 중/,
    )
    await assert.rejects(
      service.removeWorkspace(directory, async () => {}),
      /이미 Worktree/,
    )
    release()
    assert.match((await removing).warning ?? '', /브랜치 삭제 실패/)
    assert.deepEqual(await service.all(), [])
    const saved = JSON.parse(await readFile(file, 'utf8'))
    assert.deepEqual(saved.sessions, [])
    const restored = new AgentService(file, () => {})
    assert.deepEqual(await restored.all(), [])
    await restored.close()
  } finally {
    release()
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})

test('작업 시작 응답을 기다리는 동안 Worktree와 작업 삭제를 거부한다', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-session-starting-'))
  const service = new AgentService(join(directory, 'sessions.json'), () => {})
  let entered!: () => void
  let release!: () => void
  const started = new Promise<void>((resolve) => {
    entered = resolve
  })
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  service.client.start = () => {
    entered()
    return gate
  }
  try {
    await service.all()
    const sending = service.send({
      sessionId: 'starting-session',
      workspace: directory,
      text: '시작 중 요청',
    })
    const rejected = assert.rejects(sending, /Codex에 연결되어 있지 않습니다/)
    await started
    await assert.rejects(
      service.removeWorkspace(directory, async () => {}),
      /진행 중이거나 시작 중/,
    )
    await assert.rejects(service.delete('starting-session'), /실행 중/)
    release()
    await rejected
  } finally {
    release()
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})

test('삭제 의도 없는 오프라인 대화는 보존하고 삭제 실패 시 대화를 유지한다', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-session-restore-'))
  const file = join(directory, 'sessions.json')
  const session: AgentSession = {
    id: 'offline-session',
    workspace: join(directory, 'offline'),
    title: '오프라인 대화',
    status: 'completed',
    messages: [],
    requests: [],
    updatedAt: Date.now(),
  }
  await writeFile(file, JSON.stringify([session]), 'utf8')
  const service = new AgentService(file, () => {})
  try {
    assert.equal((await service.all()).length, 1)
    await assert.rejects(
      service.removeWorkspace(session.workspace, async () => {
        throw new Error('Git 삭제 실패')
      }),
      /Git 삭제 실패/,
    )
    assert.equal((await service.all()).length, 1)
    const saved = JSON.parse(await readFile(file, 'utf8'))
    assert.deepEqual(saved.removalIntents, [])
  } finally {
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})

test('폴더 삭제 뒤 저장에 실패한 기록은 해당 삭제 경로에 한해 재시작에서 제외한다', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-session-intent-'))
  const file = join(directory, 'sessions.json')
  const workspace = join(directory, 'removed')
  const session: AgentSession = {
    id: 'removed-session',
    workspace,
    title: '삭제된 대화',
    status: 'completed',
    messages: [],
    requests: [],
    updatedAt: Date.now(),
  }
  const key = process.platform === 'win32' ? workspace.toLowerCase() : workspace
  await writeFile(
    file,
    JSON.stringify({
      sessions: [
        session,
        {
          ...session,
          id: 'nested-child',
          parentSessionId: session.id,
          workspace: join(workspace, 'subdir'),
        },
        {
          ...session,
          id: 'external-child',
          parentSessionId: 'nested-child',
          workspace: directory,
        },
      ],
      removalIntents: [key],
    }),
    'utf8',
  )
  const service = new AgentService(file, () => {})
  try {
    assert.deepEqual(await service.all(), [])
  } finally {
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})

test('삭제 후 저장 실패는 부분 성공으로 보고하고 삭제 의도로 재시작 복원을 막는다', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-session-partial-'))
  const workspace = join(directory, 'workspace')
  await mkdir(workspace)
  const file = join(directory, 'sessions.json')
  const session: AgentSession = {
    id: 'partial-session',
    workspace,
    title: '삭제할 대화',
    status: 'completed',
    messages: [],
    requests: [],
    updatedAt: Date.now(),
  }
  await writeFile(file, JSON.stringify([session]), 'utf8')
  const service = new AgentService(file, () => {})
  const storage = service as unknown as { persist: () => Promise<void> }
  const persist = storage.persist.bind(service)
  let saves = 0
  try {
    await service.all()
    storage.persist = () =>
      ++saves === 1 ? persist() : Promise.reject(new Error('디스크 저장 실패'))
    const result = await service.removeWorkspace(workspace, async () => {
      await rm(workspace, { recursive: true })
      return { warning: '연결된 로컬 브랜치 삭제 실패' }
    })
    assert.match(result.warning ?? '', /Worktree 삭제는 완료/)
    assert.match(result.warning ?? '', /브랜치 삭제 실패/)
    assert.deepEqual(await service.all(), [])
    const restored = new AgentService(file, () => {})
    assert.deepEqual(await restored.all(), [])
    await restored.close()
  } finally {
    storage.persist = persist
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})

test('삭제 의도를 저장하지 못하면 폴더 삭제를 실행하지 않는다', async () => {
  const directory = await mkdtemp(
    join(tmpdir(), 'lite-ide-session-save-failure-'),
  )
  const service = new AgentService(join(directory, 'sessions.json'), () => {})
  const storage = service as unknown as { persist: () => Promise<void> }
  const persist = storage.persist.bind(service)
  let removed = false
  try {
    await service.all()
    storage.persist = () => Promise.reject(new Error('디스크 저장 실패'))
    await assert.rejects(
      service.removeWorkspace(directory, async () => {
        removed = true
      }),
      /디스크 저장 실패/,
    )
    assert.equal(removed, false)
  } finally {
    storage.persist = persist
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})

test('서버 사용자 입력 ID가 달라도 입력은 한 번만 기록하고 동일 문장의 다음 턴은 보존한다', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'lite-ide-echo-'))
  const service = new AgentService(join(directory, 'sessions.json'), () => {})
  let turn = 0
  service.client.start = async () => {}
  service.client.request = async (method, params) => {
    if (method === 'thread/start')
      return { thread: { id: 'echo-thread' } } as never
    if (method === 'turn/start') {
      const id = `server-input-${++turn}`
      const item = {
        id,
        type: 'userMessage',
        content: [{ type: 'text', text: '동일한 명령' }],
      }
      for (const method of ['item/started', 'item/completed'])
        service.client.onMessage({
          method,
          params: { threadId: 'echo-thread', item },
        })
      service.client.onMessage({
        method: 'turn/completed',
        params: {
          threadId: 'echo-thread',
          turn: { id: `turn-${turn}`, status: 'completed' },
        },
      })
      assert.notEqual(id, params?.clientUserMessageId)
      return { turn: { id: `turn-${turn}` } } as never
    }
    return {} as never
  }
  try {
    await service.send({
      sessionId: 'echo-session',
      workspace: directory,
      text: '동일한 명령',
    })
    let messages = (await service.all())[0].messages.filter(
      (item) => item.kind === 'user',
    )
    assert.equal(messages.length, 1)
    assert.equal(messages[0].id, 'server-input-1')
    await service.send({
      sessionId: 'echo-session',
      workspace: directory,
      text: '동일한 명령',
    })
    messages = (await service.all())[0].messages.filter(
      (item) => item.kind === 'user',
    )
    assert.equal(messages.length, 2)
    assert.deepEqual(
      messages.map((item) => item.id),
      ['server-input-1', 'server-input-2'],
    )
  } finally {
    await service.close()
    await rm(directory, { recursive: true, force: true })
  }
})
