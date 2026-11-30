import { createReadStream } from 'node:fs'
import { readdir, stat } from 'node:fs/promises'
import { join } from 'node:path'
import type { CodexUsageAmount, CodexUsageHistory, CodexUsagePeriod } from '../shared/codex-usage-history.ts'

// USD per million input, cached input, and output tokens at standard short-context rates.
// https://developers.openai.com/api/docs/pricing (2026-11-30)
const rates = new Map<string, [number, number, number]>([
  ['gpt-6.2-astra', [8, 0.4, 40]],
  ['gpt-6.2-sol', [2, 0.1, 10]],
  ['gpt-6-astra', [10, 1, 50]],
  ['gpt-6.1-sol', [2, 0.1, 10]],
  ['gpt-6.1-terra', [1, 0.05, 5]],
  ['gpt-6-sol', [2, 0.2, 10]],
  ['gpt-6-luna', [0.1, 0.01, 0.5]],
  ['gpt-5.6-sol', [4, 0.4, 20]],
  ['gpt-5.6-terra', [2, 0.2, 12]],
  ['gpt-5.6-luna', [0.2, 0.02, 1.2]],
])

const relevantRow = /"type"\s*:\s*"(?:session_meta|turn_context|token_usage_record)"/
const emptyAmount = (): CodexUsageAmount => ({ tokens: 0, unpricedTokens: 0, usd: 0 })
const dateKey = (date: Date) => `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
const isTokenCount = (value: unknown): value is number =>
  typeof value === 'number' && Number.isSafeInteger(value) && value >= 0

type UsageRecord = CodexUsageAmount & { date: string; responseId: string }
type FileUsage = { size: number; modifiedAt: number; records: UsageRecord[] }
type RolloutRow = {
  type?: string
  timestamp?: string
  payload?: {
    model_provider?: string
    model?: string
    turn_id?: string
    response_id?: string
    usage?: {
      input_tokens?: number
      cached_input_tokens?: number
      output_tokens?: number
      cache_write_input_tokens?: number
    }
  }
}

async function readUsageFile(path: string, size: number): Promise<UsageRecord[]> {
  if (!size) return []
  const models = new Map<string, string>()
  const records: UsageRecord[] = []
  let provider = ''
  let tail = ''
  for await (const chunk of createReadStream(path, { encoding: 'utf8', end: size - 1 })) {
    const lines = (tail + chunk).split('\n')
    tail = lines.pop() ?? ''
    for (const line of lines) {
      if (!relevantRow.test(line)) continue
      let row: RolloutRow
      try { row = JSON.parse(line) } catch { continue }
      const payload = row?.payload
      if (!payload) continue
      if (row.type === 'session_meta') provider = payload.model_provider ?? ''
      if (row.type === 'turn_context' && provider === 'openai' && payload.turn_id && payload.model)
        models.set(payload.turn_id, payload.model)
      if (row.type !== 'token_usage_record' || !payload.usage || !payload.response_id || !row.timestamp) continue

      const at = new Date(row.timestamp)
      const { input_tokens: input, cached_input_tokens: cached = 0, output_tokens: output, cache_write_input_tokens: cacheWrite = 0 } = payload.usage
      if (!Number.isFinite(at.getTime()) || !isTokenCount(input) || !isTokenCount(cached) || cached > input || !isTokenCount(output)) continue
      const price = cacheWrite === 0 ? rates.get(models.get(payload.turn_id ?? '') ?? '') : undefined
      const tokens = input + output
      const usd = price ? ((input - cached) * price[0] + cached * price[1] + output * price[2]) / 1_000_000 : 0
      records.push({ responseId: payload.response_id, date: dateKey(at), tokens, usd, unpricedTokens: price ? 0 : tokens })
    }
  }
  return records
}

function addAmount(total: CodexUsageAmount, amount: CodexUsageAmount) {
  total.tokens += amount.tokens
  total.unpricedTokens += amount.unpricedTokens
  total.usd += amount.usd
}

export class CodexUsageHistoryService {
  private readonly files = new Map<string, FileUsage>()
  private readonly codexHome: string
  private pending?: Promise<CodexUsageHistory>

  constructor(codexHome: string) {
    this.codexHome = codexHome
  }

  read(now = new Date()): Promise<CodexUsageHistory> {
    return this.pending ??= this.collect(now).finally(() => { this.pending = undefined })
  }

  private async collect(now: Date): Promise<CodexUsageHistory> {
    const year = now.getFullYear(), month = now.getMonth(), day = now.getDate()
    const today = dateKey(now)
    const monthStart = new Date(year, month, 1)
    const previousMonth = new Date(year, month - 1, 1)
    const last30Days = new Date(year, month, day - 29)
    const earliest = Math.min(previousMonth.getTime(), last30Days.getTime())
    const ranges: Record<CodexUsagePeriod, [string, string]> = {
      thisMonth: [dateKey(monthStart), today],
      lastMonth: [dateKey(previousMonth), dateKey(new Date(year, month, 0))],
      last7Days: [dateKey(new Date(year, month, day - 6)), today],
      last30Days: [dateKey(last30Days), today],
    }
    const present = new Set<string>()
    const responses = new Map<string, UsageRecord>()
    for (const folder of ['sessions', 'archived_sessions']) {
      const entries = await readdir(join(this.codexHome, folder), { recursive: true, withFileTypes: true })
        .catch((error: NodeJS.ErrnoException) => { if (error.code === 'ENOENT') return []; throw error })
      for (const entry of entries) {
        if (!entry.isFile() || !/^rollout-.*\.jsonl$/.test(entry.name)) continue
        const path = join(entry.parentPath, entry.name)
        try {
          const info = await stat(path)
          if (info.mtimeMs < earliest) continue
          let file = this.files.get(path)
          if (file?.modifiedAt !== info.mtimeMs || file.size !== info.size) {
            file = { size: info.size, modifiedAt: info.mtimeMs, records: await readUsageFile(path, info.size) }
            this.files.set(path, file)
          }
          present.add(path)
          for (const record of file.records) {
            const previous = responses.get(record.responseId)
            if (!previous || (previous.unpricedTokens && !record.unpricedTokens)) responses.set(record.responseId, record)
          }
        } catch (error) {
          // 조회 중 Codex가 보관함으로 옮긴 파일은 다음 조회에서 다시 발견합니다.
          if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error
        }
      }
    }
    for (const path of this.files.keys()) if (!present.has(path)) this.files.delete(path)

    const days = new Map<string, CodexUsageAmount>()
    for (const { date, ...record } of responses.values()) {
      if (date > today) continue
      const amount = days.get(date) ?? emptyAmount()
      addAmount(amount, record)
      days.set(date, amount)
    }
    const history = {} as CodexUsageHistory
    for (const period of Object.keys(ranges) as CodexUsagePeriod[]) {
      const [from, through] = ranges[period]
      const total = emptyAmount()
      const periodDays = [...days.entries()].filter(([date]) => date >= from && date <= through)
        .sort(([left], [right]) => right.localeCompare(left))
        .map(([date, amount]) => {
          addAmount(total, amount)
          return { date, ...amount }
        })
      history[period] = { from, through, total, days: periodDays }
    }
    return history
  }
}
