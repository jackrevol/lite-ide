import type { AgentSession, StartupSnapshot, TerminalSnapshot } from '../../../shared/types'
import { isFinishedSession, millisecondsPerDay } from '../../../shared/session-tabs.ts'

export function isDismissedSubagentTab(session: AgentSession, dismissedTurn: unknown) {
  return !!session.parentSessionId && typeof dismissedTurn === 'string' &&
    session.status !== 'running' && session.status !== 'waiting' && !session.requests.length &&
    (!dismissedTurn || !session.turnId || dismissedTurn === session.turnId)
}

export function isExpiredSessionTab(session: AgentSession, retentionDays: number, now: number) {
  const finishedAt = session.finishedAt ?? session.updatedAt
  return retentionDays > 0 && isFinishedSession(session) &&
    Number.isFinite(finishedAt) && finishedAt > 0 && now - finishedAt >= retentionDays * millisecondsPerDay
}

export interface SessionIndicatorStatus {
  state: 'disconnected' | 'running' | 'waiting' | 'completed'
  label: '연결 안 됨' | '작업 중' | '질문 대기 중' | '작업 완료됨'
  detail?: string
}

export type WorkspaceTaskIndicatorStatus = SessionIndicatorStatus | {
  state: 'startup'
  label: 'Startup 스크립트 실행 중'
  detail?: never
}

const subagentTabPriority = { running: 0, waiting: 1, completed: 2, disconnected: 2 }

export function agentSessionStatus(session: AgentSession): SessionIndicatorStatus {
  if (session.observationError)
    return { state: 'disconnected', label: '연결 안 됨', detail: `세션 상태 확인 실패: ${session.observationError}` }
  if (session.closed && ['running', 'waiting', 'idle'].includes(session.status))
    return { state: 'disconnected', label: '연결 안 됨', detail: '종료된 세션입니다.' }
  if (session.requests.length || session.status === 'waiting')
    return { state: 'waiting', label: '질문 대기 중' }
  if (session.status === 'running') return { state: 'running', label: '작업 중' }
  const detail = session.status === 'failed' ? '작업 실패'
    : session.status === 'interrupted' ? '작업 중단'
      : session.status === 'idle' ? '입력 대기 중' : undefined
  return { state: 'completed', label: '작업 완료됨', ...(detail ? { detail } : {}) }
}

export function workspaceTaskStatus(
  sessions: AgentSession[],
  workspace: string,
  platform: string,
  terminal?: TerminalSnapshot,
  startupStatus?: StartupSnapshot['status'],
): WorkspaceTaskIndicatorStatus {
  if (startupStatus === 'running')
    return { state: 'startup', label: 'Startup 스크립트 실행 중' }
  if (!terminal?.running || terminal.kind !== 'codex')
    return { state: 'disconnected', label: '연결 안 됨' }
  if (terminal.waitingForInput)
    return { state: 'waiting', label: '질문 대기 중' }

  // 과거 대화나 자식 세션의 완료 기록이 현재 작업 상태를 덮지 않게 합니다.
  const root = workspaceSessions(sessions, workspace, platform)
    .filter((session) => !session.parentSessionId && (
      !session.closed || ['completed', 'failed', 'interrupted'].includes(session.status)
    ))
    .sort((a, b) => b.updatedAt - a.updatedAt)[0]
  // 세션 미관측이나 일반 입력 대기는 질문·승인 요청의 근거가 아닙니다.
  if (!root)
    return { state: 'disconnected', label: '연결 안 됨', detail: '세션 상태 확인 중' }
  return agentSessionStatus(root)
}

export function sameWorkspace(a: string, b: string, platform: string) {
  const normalize = (path: string) => {
    const value = path.replaceAll('\\', '/').replace(/\/+$/, '')
    return platform === 'win32' ? value.toLowerCase() : value
  }
  return normalize(a) === normalize(b)
}

export function workspaceSessions(
  sessions: AgentSession[],
  workspace: string,
  platform: string,
) {
  if (!workspace) return []
  return sessions
    .filter((session) => sameWorkspace(session.workspace, workspace, platform))
    .sort((a, b) => {
      if (!!a.parentSessionId !== !!b.parentSessionId)
        return a.parentSessionId ? 1 : -1
      if (a.parentSessionId) {
        const priority = subagentTabPriority[agentSessionStatus(a).state] - subagentTabPriority[agentSessionStatus(b).state]
        if (priority) return priority
      }
      // 같은 우선순위에서는 세션 갱신이나 이름 변경으로 순서가 바뀌지 않습니다.
      return a.id.localeCompare(b.id)
    })
}
