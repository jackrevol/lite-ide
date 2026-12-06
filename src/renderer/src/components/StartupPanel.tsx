import { useState } from 'react'
import { LoaderCircle, Play, Square } from 'lucide-react'
import type { StartupSnapshot } from '../../../shared/types'

export function StartupPanel({ workspace, project, snapshot, onSnapshot, onContinue, onError }: {
  workspace: string
  project: string
  snapshot: StartupSnapshot
  onSnapshot: (snapshot: StartupSnapshot) => void
  onContinue: () => void
  onError: (error: string) => void
}) {
  const [pending, setPending] = useState(false)
  const perform = async (action: () => Promise<void>) => {
    setPending(true)
    try { await action() }
    catch (cause) { onError(cause instanceof Error ? cause.message : String(cause)) }
    finally { setPending(false) }
  }
  const run = () => perform(async () => {
    onContinue()
    const result = await window.desktop.runStartup(project, workspace)
    if (result) onSnapshot(result)
    else onError('프로젝트 설정에서 Startup 스크립트 파일의 상대 경로를 입력하고 저장해 주세요.')
  })
  const skip = () => perform(async () => {
    onContinue()
    onSnapshot(await window.desktop.skipStartup(project, workspace))
  })
  const running = snapshot.status === 'running'
  const status = running ? '실행 중' : snapshot.status === 'failed' ? '실패' : '미완료'
  return <section className="startup-panel startup-blocked" aria-label="Startup 스크립트">
    <div className="startup-heading">
      <div className="startup-title">
        {running && <LoaderCircle size={12} className="spinning" />}
        <span>Startup · {status}{snapshot.exitCode !== undefined ? ` (${snapshot.exitCode})` : ''}</span>
      </div>
      {running ? <button aria-label="Startup 중지" disabled={pending} onClick={() => void perform(() => window.desktop.stopStartup(workspace))}>
        <Square size={12} /> 중지
      </button> : <div className="startup-actions">
        <button aria-label="Startup 실행" disabled={pending} onClick={() => void run()}><Play size={12} /> 다시 실행</button>
        <button disabled={pending} onClick={() => void skip()}>초기화 건너뛰고 시작</button>
      </div>}
    </div>
    <div className="startup-details">
      <p role="status">{running ? 'Worktree 초기화 중입니다. 성공적으로 완료되면 에이전트를 시작합니다.' : '프로젝트의 Startup 스크립트가 완료되지 않아 에이전트를 시작하지 않았습니다.'}</p>
      {snapshot.error && <p role="alert">{snapshot.error}</p>}
      {snapshot.scriptPath && <small>프로젝트 스크립트 · {snapshot.scriptPath}</small>}
      <pre aria-label="Startup 로그">{snapshot.output || '출력이 없습니다.'}</pre>
      <small>작업 폴더 · {workspace}</small>
    </div>
  </section>
}
