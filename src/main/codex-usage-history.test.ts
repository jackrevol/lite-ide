import assert from 'node:assert/strict'
import { mkdtemp, mkdir, rm, appendFile, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { CodexUsageHistoryService } from './codex-usage-history.ts'

const row = (type: string, payload: object, timestamp?: string) => JSON.stringify({ type, payload, timestamp }) + '\n'
const usage = (date: Date, turn: string, response: string, input: number, cached: number, output: number) =>
  row('token_usage_record', { turn_id: turn, response_id: response,
    usage: { input_tokens: input, cached_input_tokens: cached, output_tokens: output } }, date.toISOString())

test('기간별 사용량은 실제 요청별 토큰을 단가로 환산하고 복제된 기록을 한 번만 집계한다', async (t) => {
  const root = await mkdtemp(join(tmpdir(), 'lite-codex-usage-'))
  t.after(() => rm(root, { recursive: true, force: true }))
  const now = new Date(2026, 10, 30, 12)
  const sessions = join(root, 'sessions', '2026', '11')
  const archive = join(root, 'archived_sessions')
  await mkdir(sessions, { recursive: true })
  await mkdir(archive, { recursive: true })
  const session = join(sessions, 'rollout-one.jsonl')
  const metadata = row('session_meta', { model_provider: 'openai' })
  const sol = row('turn_context', { turn_id: 'sol', model: 'gpt-6.2-sol' })
  const november = usage(new Date(2026, 10, 29, 21), 'sol', 'new', 100_000, 60_000, 10_000)
  await writeFile(session, metadata + sol + november +
    row('event_msg', { type: 'token_count', info: { last_token_usage: { input_tokens: 100_000 } } }) +
    row('turn_context', { turn_id: 'astra', model: 'gpt-6.2-astra' }) +
    usage(new Date(2026, 10, 1, 0), 'astra', 'early', 0, 0, 100_000), 'utf8')
  await writeFile(join(archive, 'rollout-copy.jsonl'), metadata + sol + november +
    row('turn_context', { turn_id: 'unknown', model: 'unpriced-model' }) +
    usage(new Date(2026, 9, 31, 23, 59), 'unknown', 'old', 3_000, 0, 0), 'utf8')

  const service = new CodexUsageHistoryService(root)
  const summary = await service.read(now)
  assert.equal(summary.thisMonth.total.tokens, 210_000)
  assert.ok(Math.abs(summary.thisMonth.total.usd - 4.186) < 1e-9)
  assert.equal(summary.last7Days.total.tokens, 110_000)
  assert.equal(summary.last7Days.total.usd, 0.186)
  assert.equal(summary.last30Days.from, '2026-11-01')
  assert.deepEqual(summary.lastMonth.total, { tokens: 3_000, unpricedTokens: 3_000, usd: 0 })
  assert.deepEqual(summary.thisMonth.days.map((day) => day.date), ['2026-11-29', '2026-11-01'])

  const appended = usage(now, 'sol', 'latest', 0, 0, 1_000)
  await appendFile(session, appended.slice(0, -1))
  assert.equal((await service.read(now)).thisMonth.total.tokens, 210_000)
  await appendFile(session, '\n')
  assert.equal((await service.read(now)).thisMonth.total.tokens, 211_000)
})
