export type CodexUsagePeriod = 'thisMonth' | 'lastMonth' | 'last7Days' | 'last30Days'

export interface CodexUsageAmount {
  tokens: number
  unpricedTokens: number
  usd: number
}

export type CodexUsageHistory = Record<CodexUsagePeriod, {
  from: string
  through: string
  total: CodexUsageAmount
  days: (CodexUsageAmount & { date: string })[]
}>
