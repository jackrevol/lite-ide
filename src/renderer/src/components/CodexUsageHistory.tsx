import { useEffect, useRef, useState } from 'react'
import { ChevronRight, X } from 'lucide-react'
import type { CodexUsageAmount, CodexUsageHistory as UsageHistory, CodexUsagePeriod } from '../../../shared/codex-usage-history'
import { Button } from './ui/button'

const periods: Record<CodexUsagePeriod, string> = {
  thisMonth: '이번 달', lastMonth: '지난달', last7Days: '최근 7일', last30Days: '최근 30일',
}
const dollars = new Intl.NumberFormat('ko-KR', { style: 'currency', currency: 'USD', currencyDisplay: 'narrowSymbol' })
const numbers = new Intl.NumberFormat('ko-KR')
const estimate = ({ usd, tokens, unpricedTokens }: CodexUsageAmount) => {
  if (!tokens) return '기록 없음'
  if (tokens === unpricedTokens) return '환산 정보 없음'
  const value = usd > 0 && usd < 0.01 ? '$0.01 미만' : dollars.format(usd)
  return unpricedTokens ? `${value} · 일부` : value
}

export function CodexUsageHistory({ refreshKey }: { refreshKey: number }) {
  const [history, setHistory] = useState<UsageHistory>()
  const [error, setError] = useState(false)
  const [open, setOpen] = useState(false)

  useEffect(() => {
    let disposed = false
    let pending = false
    const read = async () => {
      if (pending) return
      pending = true
      try {
        const result = await window.desktop.codexUsageHistory()
        if (!disposed) { setHistory(result); setError(false) }
      } catch {
        if (!disposed) setError(true)
      } finally { pending = false }
    }
    void read()
    const timer = window.setInterval(() => void read(), 60000)
    window.addEventListener('focus', read)
    return () => {
      disposed = true
      window.clearInterval(timer)
      window.removeEventListener('focus', read)
    }
  }, [refreshKey])

  const month = history ? estimate(history.thisMonth.total) : error ? '조회 실패' : '조회 중…'
  return <>
    <button className="usage-row usage-history-summary" type="button" aria-haspopup="dialog"
      aria-label="Codex 사용 가치 상세" aria-description={`이번 달 API 환산 ${month}`} onClick={() => setOpen(true)}>
      <span>이번 달 API 환산</span>
      <strong>{month}</strong>
      <ChevronRight size={12} aria-hidden="true" />
    </button>
    {open ? <UsageHistoryDialog history={history} error={error} close={() => setOpen(false)} /> : null}
  </>
}

function UsageHistoryDialog({ history, error, close }: { history?: UsageHistory; error: boolean; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null)
  const [period, setPeriod] = useState<CodexUsagePeriod>('thisMonth')
  const selected = history?.[period]
  useEffect(() => { dialog.current?.showModal() }, [])

  return <dialog ref={dialog} className="usage-history-dialog" aria-labelledby="usage-history-title" onClose={close}>
    <header>
      <div>
        <h2 id="usage-history-title">Codex 사용 가치</h2>
        <p>이 기기의 Codex 기록 · API 표준 단가 (2026-11-30, 짧은 컨텍스트)</p>
      </div>
      <Button type="button" variant="ghost" size="icon-sm" aria-label="닫기" onClick={() => dialog.current?.close()}><X size={16} /></Button>
    </header>
    <label className="usage-history-period">
      기간
      <select value={period} onChange={(event) => setPeriod(event.target.value as CodexUsagePeriod)}>
        {Object.entries(periods).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
      </select>
      {selected ? <span>{selected.from} ~ {selected.through}</span> : null}
    </label>
    {error ? <p className="usage-history-state" role="status">일부 기록을 읽지 못했습니다. 사용량을 새로고침해 주세요.</p> : null}
    {selected ? <>
      <div className="usage-history-total">
        <div><span>추정 사용 가치</span><strong>{estimate(selected.total)}</strong></div>
        <div><span>총 토큰</span><strong>{numbers.format(selected.total.tokens)}</strong></div>
      </div>
      {selected.total.unpricedTokens > 0 ? <p className="usage-history-state">{numbers.format(selected.total.unpricedTokens)}토큰은 단가를 확인할 수 없어 금액 합계에서 제외했습니다.</p> : null}
      {selected.days.length ? <div className="usage-history-days"><table aria-label="일별 Codex 사용량">
        <thead><tr><th scope="col">날짜</th><th scope="col">토큰</th><th scope="col">추정 가치</th></tr></thead>
        <tbody>{selected.days.map((day) => <tr key={day.date}>
          <th scope="row">{day.date}</th><td>{numbers.format(day.tokens)}</td><td>{estimate(day)}</td>
        </tr>)}</tbody>
      </table></div> : <p className="usage-history-state">선택한 기간에 기록된 사용량이 없습니다.</p>}
    </> : error ? null : <p className="usage-history-state" role="status">사용 기록을 불러오는 중입니다…</p>}
  </dialog>
}
