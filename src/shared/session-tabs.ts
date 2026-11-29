import type { AgentSession } from './types.ts'

export const defaultSessionTabRetentionDays = 14
export const millisecondsPerDay = 24 * 60 * 60 * 1000

export function validSessionTabRetentionDays(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

export function isFinishedSession(session: Pick<AgentSession, 'status' | 'requests'>) {
  return !session.requests.length && ['completed', 'failed', 'interrupted'].includes(session.status)
}
