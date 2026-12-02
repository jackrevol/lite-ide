import { useEffect, useState } from 'react'
import type { SubRepository } from '../../../shared/types'
import { ChangedFilesTree } from './ChangedFilesTree'

export function SubRepositoryDiffs(props: {
  workspace: string
  query: string
  selected: string
  onSelect: (path: string) => void
  onError: (cause: unknown) => void
  refresh: number
}) {
  const [repositories, setRepositories] = useState<SubRepository[]>([])
  const [error, setError] = useState('')
  useEffect(() => {
    let disposed = false
    void window.desktop.readSubRepositories(props.workspace).then((result) => {
      if (!disposed) { setRepositories(result); setError('') }
    }).catch((cause) => {
      if (!disposed) setError(cause instanceof Error ? cause.message : String(cause))
    })
    return () => { disposed = true }
  }, [props.workspace, props.refresh])
  if (!repositories.length && !error) return null
  return <section className="ignored-files" aria-label="서브 레포 diff">
    <h3>서브 레포 diff <span className="count">{repositories.reduce((sum, repo) => sum + repo.totalChanges, 0)}</span></h3>
    {error && <p className="ignored-note" role="alert">{error}</p>}
    {repositories.map((repo) => <section key={repo.path} aria-label={repo.path}>
      <h3>{repo.path} <span className="count">{repo.totalChanges}</span></h3>
      {repo.error ? <p className="ignored-note" role="alert">{repo.error}</p> : repo.totalChanges ?
        <ChangedFilesTree files={repo.changes} query={props.query} workspace={props.workspace} selected={props.selected} onSelect={props.onSelect} onError={props.onError} /> :
        <p className="ignored-note">변경 사항이 없습니다.</p>}
      {repo.totalChanges > repo.changes.length && <p className="file-limit">{repo.changes.length} / {repo.totalChanges}개 파일 표시</p>}
    </section>)}
  </section>
}
