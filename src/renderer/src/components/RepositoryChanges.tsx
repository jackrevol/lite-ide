import { memo, useEffect, useRef, useState } from 'react'
import { Check, GitBranch, GitCompareArrows, LoaderCircle, RefreshCw, Search } from 'lucide-react'
import type { RepositorySnapshot, SubRepository } from '../../../shared/types'
import { ChangedFilesTree } from './ChangedFilesTree'
import { Button } from './ui/button'
import { TabsPrimitive as Tabs } from './ui/tabs'

export const RepositoryChanges = memo(function RepositoryChanges({
  visible, workspace, branch, repository, loading, selected, onSelect, onError, refresh, onRefresh,
}: {
  visible: boolean
  workspace: string
  branch?: string
  repository: RepositorySnapshot
  loading: boolean
  selected: string
  onSelect: (path: string) => void
  onError: (cause: unknown) => void
  refresh?: number
  onRefresh: () => void
}) {
  const [subRepositories, setSubRepositories] = useState<SubRepository[]>([])
  const [error, setError] = useState('')
  const [activeRepository, setActiveRepository] = useState('')
  const [query, setQuery] = useState('')
  const lastRefresh = useRef<number | undefined>(undefined)
  const { isGitRepository } = repository

  useEffect(() => {
    if (!workspace || !isGitRepository) {
      lastRefresh.current = undefined
      setSubRepositories([])
      setActiveRepository('')
      setError('')
      return
    }
    if (!visible || refresh === undefined || lastRefresh.current === refresh) return
    let disposed = false
    void window.desktop.readSubRepositories(workspace).then((result) => {
      if (disposed) return
      lastRefresh.current = refresh
      setSubRepositories((previous) => previous.length === result.length && previous.every((repo, index) => {
        const next = result[index]
        return repo.path === next.path && repo.totalChanges === next.totalChanges && repo.error === next.error &&
          repo.changes.length === next.changes.length && repo.changes.every((file, fileIndex) =>
            file.path === next.changes[fileIndex].path && file.status === next.changes[fileIndex].status)
      }) ? previous : result)
      setActiveRepository((previous) => result.some((repo) => repo.path === previous) ? previous : '')
      setError('')
    }).catch((cause) => {
      if (!disposed) {
        const message = cause instanceof Error ? cause.message : String(cause)
        setError(message.replace(/^Error invoking remote method 'repository:sub-repositories': (?:Error: )?/, ''))
      }
    })
    return () => { disposed = true }
  }, [workspace, isGitRepository, refresh, visible])

  const repositories: SubRepository[] = [
    { path: '', changes: repository.changes, totalChanges: repository.totalChanges },
    ...(isGitRepository ? subRepositories : []),
  ]
  const totalChanges = repositories.reduce((sum, repo) => sum + repo.totalChanges, 0)
  const active = repositories.find((repo) => repo.path === activeRepository) ?? repositories[0]

  return <div className="repository-changes-view" hidden={!visible}>
    <div className="changes-heading">
      <h2>
        <GitCompareArrows size={15} />
        변경 사항
        <span className="count">{totalChanges}</span>
      </h2>
      <Button variant="ghost" size="icon-sm" aria-label="변경 사항 새로고침"
        disabled={!workspace || loading} onClick={onRefresh}>
        <RefreshCw className={loading ? 'spinning' : ''} />
      </Button>
    </div>
    <div className="changes-summary">
      <GitBranch size={13} />
      <span>{branch ?? '작업 공간'}</span>
      <span className="muted">Working tree</span>
    </div>
    {workspace ? (
      <Tabs.Root className="repository-changes" value={active.path} onValueChange={setActiveRepository}>
        <Tabs.List className="repository-tabs" aria-label="변경 사항 저장소" activateOnFocus>
          {repositories.map((repo) => (
            <Tabs.Tab key={repo.path} value={repo.path} title={repo.path || '메인 레포'}
              aria-description={`${repo.totalChanges}개 변경`}>
              <span className="repository-tab-name">{repo.path || '메인 레포'}</span>
              <span className="count" aria-hidden="true">{repo.totalChanges}</span>
            </Tabs.Tab>
          ))}
        </Tabs.List>
        {active.changes.length > 0 && (
          <label className="file-search">
            <Search size={13} />
            <input aria-label="변경 파일 검색" placeholder="파일 검색…" value={query}
              onChange={(event) => setQuery(event.target.value)} />
          </label>
        )}
        {isGitRepository && error && <p className="repository-changes-error" role="alert">{error}</p>}
        {repositories.map((repo) => (
          <Tabs.Panel key={repo.path} value={repo.path} className="changes-content"
            hidden={repo.path !== active.path} keepMounted>
            {repo.error ? (
              <p className="repository-changes-error" role="alert">{repo.error}</p>
            ) : !repo.path && loading ? (
              <div className="panel-empty">
                <LoaderCircle size={20} className="spinning" />
                <p>변경 사항 확인 중</p>
              </div>
            ) : repo.changes.length ? (
              <ChangedFilesTree files={repo.changes} query={query} workspace={workspace}
                selected={selected} onSelect={onSelect} onError={onError} />
            ) : (
              <div className="panel-empty">
                <Check size={25} strokeWidth={1.4} />
                {repo.path || isGitRepository ? (
                  <strong>Git 변경 사항이 없습니다</strong>
                ) : (
                  <>
                    <strong>Git 저장소가 아닙니다</strong>
                    <p>Worktree 연결을 확인하거나 작업 삭제에서 로컬 기록을 정리해 주세요.</p>
                  </>
                )}
              </div>
            )}
            {repo.totalChanges > repo.changes.length && (
              <p className="file-limit">{repo.changes.length} / {repo.totalChanges}개 파일 표시</p>
            )}
          </Tabs.Panel>
        ))}
      </Tabs.Root>
    ) : (
      <div className="changes-content">
        <div className="panel-empty">
          <GitCompareArrows size={25} strokeWidth={1.4} />
          <strong>작업을 선택해 주세요</strong>
          <p>전용 Worktree의 변경 사항이 여기에 표시됩니다.</p>
        </div>
      </div>
    )}
  </div>
})
