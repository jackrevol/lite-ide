import { useEffect, useRef } from 'react'
import { Bot, Code2, FileCode2, ListX, Plus, Terminal, X } from 'lucide-react'
import type { WorkspaceTaskIndicatorStatus } from '../lib/workspace-sessions'
import { SessionStatusIndicator } from './SessionStatusIndicator'

type TaskTab = {
  id: string
  title: string
  status?: WorkspaceTaskIndicatorStatus
  kind?: 'terminal' | 'session' | 'subagent' | 'diff'
  detail?: string
  closable?: boolean
}

const tabGroups = [
  { id: 'main', label: '메인' },
  { id: 'subagents', label: '서브' },
  { id: 'files', label: '파일' },
] as const

type TabGroup = (typeof tabGroups)[number]['id']

function tabGroup(kind: TaskTab['kind']): TabGroup {
  if (kind === 'subagent') return 'subagents'
  if (kind === 'diff') return 'files'
  return 'main'
}

export function TaskTabs({
  tasks,
  selected,
  onSelect,
  onAdd,
  onClose,
  onCloseFinishedSubagents,
}: {
  tasks: TaskTab[]
  selected?: string
  onSelect: (id: string) => void
  onAdd: () => void
  onClose: (id: string) => void
  onCloseFinishedSubagents: () => void
}) {
  const list = useRef<HTMLDivElement>(null)
  const closing = useRef('')
  const groupHistory = useRef(new Map<string, Partial<Record<TabGroup, string>>>())
  const groups: Record<TabGroup, TaskTab[]> = { main: [], subagents: [], files: [] }
  for (const task of tasks) groups[tabGroup(task.kind)].push(task)
  const currentGroup = tabGroup(tasks.find((task) => task.id === selected)?.kind)
  const visibleTabs = groups[currentGroup]
  const selectedIndex = visibleTabs.findIndex((task) => task.id === selected)
  const finishedSubagent = groups.subagents.find((task) => task.closable)
  const worktreeTabId = groups.main[0]?.id

  useEffect(() => {
    if (!worktreeTabId || !selected || selectedIndex < 0) return
    const previous = groupHistory.current.get(worktreeTabId)
    groupHistory.current.set(worktreeTabId, { ...previous, [currentGroup]: selected })
  }, [worktreeTabId, currentGroup, selected, selectedIndex])
  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({
      block: 'nearest',
      inline: 'nearest',
    })
  }, [selected, selectedIndex])
  useEffect(() => {
    if (!closing.current || tasks.some((task) => task.id === closing.current)) return
    closing.current = ''
    list.current?.querySelector<HTMLButtonElement>('[aria-selected="true"]')?.focus({ preventScroll: true })
  }, [tasks])
  return (
    <div className="agent-tabs-bar">
      {worktreeTabId && <div className="agent-tab-groups" role="group" aria-label="탭 그룹">
        {tabGroups.map(({ id, label }) => (
          <button
            key={id}
            type="button"
            aria-pressed={currentGroup === id}
            disabled={!groups[id].length}
            onClick={() => {
              if (id === currentGroup) return
              const recentId = groupHistory.current.get(worktreeTabId)?.[id]
              const next = groups[id].find((tab) => tab.id === recentId) ?? groups[id][0]
              if (next) onSelect(next.id)
            }}
          >
            {label}
          </button>
        ))}
      </div>}
      <div
        className="agent-tabs"
        role="tablist"
        aria-label="작업 탭"
        ref={list}
      >
        {visibleTabs.map((task, index) => (
          <div className={`agent-tab-item${task.kind === 'diff' || task.kind === 'subagent' ? ' with-close-slot' : ''}`} key={task.id}>
          <button
            role="tab"
            aria-label={task.title}
            aria-description={task.status?.state === 'startup' ? task.status.label : undefined}
            aria-selected={selected === task.id}
            aria-controls="agent-task-content"
            id={`task-tab-${task.id}`}
            tabIndex={
              selected === task.id || (!selected && index === 0) ? 0 : -1
            }
            title={task.status?.state === 'startup' ? `${task.detail ?? task.title} · ${task.status.label}` : task.detail ?? task.title}
            onClick={() => onSelect(task.id)}
            onKeyDown={(event) => {
              const next =
                event.key === 'ArrowRight'
                  ? (index + 1) % visibleTabs.length
                  : event.key === 'ArrowLeft'
                    ? (index - 1 + visibleTabs.length) % visibleTabs.length
                    : event.key === 'Home'
                      ? 0
                      : event.key === 'End'
                        ? visibleTabs.length - 1
                        : -1
              if (next < 0) return
              event.preventDefault()
              onSelect(visibleTabs[next].id)
              list.current
                ?.querySelectorAll<HTMLButtonElement>('[role="tab"]')
                [next]?.focus()
            }}
          >
            {task.kind === 'diff' ? <FileCode2 size={13} /> : task.kind === 'subagent' ? <Bot size={13} /> : task.kind === 'terminal' ? <Terminal size={13} /> : <Code2 size={13} />}
            <span>{task.title}</span>
            <span className="tab-status-slot">
              {task.status && <SessionStatusIndicator status={task.status} />}
            </span>
          </button>
          {(task.kind === 'diff' || task.closable) && <button className="tab-close" aria-label={`${task.title} 탭 닫기`} title={task.kind === 'diff' ? '변경 내용 닫기' : '탭 닫기'} onClick={(event) => {
            if (document.activeElement === event.currentTarget) closing.current = task.id
            onClose(task.id)
          }}><X size={12} /></button>}
          </div>
        ))}
      </div>
      {currentGroup === 'subagents' && <button
        className="agent-tab-close-finished"
        type="button"
        aria-label="종료된 서브에이전트 일괄 닫기"
        title="종료된 서브에이전트 일괄 닫기"
        disabled={!finishedSubagent}
        onClick={(event) => {
          if (!finishedSubagent) return
          if (document.activeElement === event.currentTarget) closing.current = finishedSubagent.id
          onCloseFinishedSubagents()
        }}
      >
        <ListX size={15} />
      </button>}
      <button
        className="agent-tab-add"
        aria-label="새 작업"
        title="새 작업 (Ctrl N)"
        onClick={onAdd}
      >
        <Plus size={15} />
      </button>
    </div>
  )
}
