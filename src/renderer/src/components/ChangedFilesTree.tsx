import { memo, useMemo, useRef, useState } from 'react'
import { ChevronDown, ChevronRight, FileCode2, Folder, FolderOpen } from 'lucide-react'
import type { ChangedFile } from '../../../shared/types'
import { buildFileTree, type FileTreeNode } from '../lib/file-tree'
import { WorktreeEntryMenu } from './WorktreeEntryMenu'

export const ChangedFilesTree = memo(function ChangedFilesTree({ files, query, workspace, selected, onSelect, onError }: {
  files: ChangedFile[]
  query: string
  workspace: string
  selected: string
  onSelect: (path: string) => void
  onError: (cause: unknown) => void
}) {
  const [collapsed, setCollapsed] = useState<Record<string, string[]>>({})
  const tree = useRef<HTMLUListElement>(null)
  const nodes = useMemo(() => buildFileTree(files, query), [files, query])
  const toggle = (path: string, close?: boolean) => setCollapsed((previous) => {
    const paths = previous[workspace] ?? []
    return { ...previous, [workspace]: (close ?? !paths.includes(path))
      ? [...new Set([...paths, path])] : paths.filter((item) => item !== path) }
  })
  const render = (node: FileTreeNode, depth: number) => {
    const expanded = !!query || !(collapsed[workspace] ?? []).includes(node.path)
    return <li key={node.path} role="none">
      <button role="treeitem" className={`file-row ${node.file ? '' : 'folder-row'} ${node.file && selected === node.path ? 'selected' : ''}`}
        style={{ paddingLeft: 12 + depth * 15 }} title={node.path} aria-label={node.path}
        data-worktree-entry-path={node.file ? node.path : undefined} aria-haspopup={node.file ? 'menu' : undefined}
        aria-expanded={node.file ? undefined : expanded} aria-selected={node.file ? selected === node.path : undefined}
        onClick={() => node.file ? onSelect(node.path) : toggle(node.path)}
        onKeyDown={(event) => {
          if (!node.file && ['ArrowRight', 'ArrowLeft'].includes(event.key)) {
            event.preventDefault()
            toggle(node.path, event.key === 'ArrowLeft')
          }
          const items = [...tree.current?.querySelectorAll<HTMLButtonElement>('[role="treeitem"]') ?? []]
          const index = items.indexOf(event.currentTarget)
          const next = event.key === 'ArrowDown' ? index + 1 : event.key === 'ArrowUp' ? index - 1 : event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : -1
          if (next >= 0 && next < items.length) { event.preventDefault(); items[next].focus() }
        }}>
        {node.file ? <><span className="tree-chevron" /><FileCode2 size={14} /></> : <>{expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}{expanded ? <FolderOpen size={14} /> : <Folder size={14} />}</>}
        <span className="tree-name">{node.name}</span>
        {node.file && <span className={`file-status ${node.file.status.includes('D') ? 'deleted' : /[?A]/.test(node.file.status) ? 'added' : ''}`}>{node.file.status.trim() === '??' ? 'U' : node.file.status.trim()}</span>}
      </button>
      {!node.file && expanded && <ul role="group">{node.children.map((child) => render(child, depth + 1))}</ul>}
    </li>
  }
  if (!nodes.length) return <p className="search-empty">검색 결과가 없습니다.</p>
  return (
    <WorktreeEntryMenu workspace={workspace} label="변경 파일 동작" onError={onError}
      list={<ul className="file-tree" role="tree" aria-label="변경 파일 트리" ref={tree} />}>
      {nodes.map((node) => render(node, 0))}
    </WorktreeEntryMenu>
  )
})
