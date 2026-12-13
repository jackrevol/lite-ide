import { LoaderCircle, X } from 'lucide-react'
import { useLayoutEffect, useRef } from 'react'

type ScrollPosition = { top: number; left: number }

export function DiffView({ path, diff, loading, scrollPosition, onScrollPosition, onClose }: {
  path: string
  diff: string
  loading: boolean
  scrollPosition?: ScrollPosition
  onScrollPosition: (position: ScrollPosition) => void
  onClose: () => void
}) {
  const pre = useRef<HTMLPreElement>(null)
  useLayoutEffect(() => {
    if (!loading && scrollPosition) pre.current?.scrollTo(scrollPosition)
  }, [loading, scrollPosition])
  const isPatch = diff.startsWith('diff --git ')
  return <section className="diff-preview main-diff" aria-label="파일 변경 내용">
    <div className="diff-heading"><span title={path}>{path}</span><button aria-label="변경 내용 닫기" onClick={onClose}><X size={14} /></button></div>
    {loading ? <div className="panel-empty"><LoaderCircle size={18} className="spinning" /></div> : <pre ref={pre} onScroll={(event) => {
      onScrollPosition({ top: event.currentTarget.scrollTop, left: event.currentTarget.scrollLeft })
    }}>{diff.split('\n').map((line, index) => {
      let className = ''
      if (isPatch) {
        if (line.startsWith('+') && !line.startsWith('+++')) className = 'diff-add'
        else if (line.startsWith('-') && !line.startsWith('---')) className = 'diff-remove'
        else if (line.startsWith('@@')) className = 'diff-hunk'
      }
      return <div key={index} className={className}><span className="line-number">{index + 1}</span>{line || ' '}</div>
    })}</pre>}
  </section>
}
