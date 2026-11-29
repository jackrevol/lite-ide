import { useRef, useState } from 'react'
import { ContextMenu } from '@base-ui/react/context-menu'
import { ChevronDown, ChevronRight, ExternalLink, FileCode2, Folder, FolderOpen } from 'lucide-react'
import type { ChangedFile, WorktreeFileAction } from '../../../shared/types'
import { buildFileTree, type FileTreeNode } from '../lib/file-tree'

export function ChangedFilesTree({ files, query, workspace, selected, onSelect, onError }: {
  files: ChangedFile[]
  query: string
  workspace: string
  selected: string
  onSelect: (path: string) => void
  onError: (cause: unknown) => void
}) {
  const [collapsed, setCollapsed] = useState<Record<string, string[]>>({})
  const menuRow = useRef<HTMLButtonElement>(null)
  const tree = useRef<HTMLUListElement>(null)
  const nodes = buildFileTree(files, query)
  function performFileAction(action: WorktreeFileAction) {
    const path = menuRow.current?.dataset.changePath
    if (path) void window.desktop.performFileAction(workspace, path, action).catch(onError)
  }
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
        data-change-path={node.file ? node.path : undefined} aria-haspopup={node.file ? 'menu' : undefined}
        aria-expanded={node.file ? undefined : expanded} aria-selected={node.file ? selected === node.path : undefined}
        onClick={() => node.file ? onSelect(node.path) : toggle(node.path)}
        onKeyDown={(event) => {
          if (node.file && (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) {
            event.preventDefault()
            const row = event.currentTarget
            const { left, bottom } = row.getBoundingClientRect()
            row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: left, clientY: bottom }))
            return
          }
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
    <ContextMenu.Root key={workspace} onOpenChange={(open, details) => {
      if (!open) return
      const source = details.event.target
      const row = source instanceof Element ? source.closest<HTMLButtonElement>('button[data-change-path]') : null
      if (!row || !tree.current?.contains(row)) {
        details.cancel()
        return
      }
      menuRow.current = row
    }}>
      <ContextMenu.Trigger render={<ul className="file-tree" role="tree" aria-label="변경 파일 트리" ref={tree} />}>
        {nodes.map((node) => render(node, 0))}
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="sidebar-menu-positioner">
          <ContextMenu.Popup className="sidebar-action-menu" aria-label="변경 파일 동작" finalFocus={menuRow}>
            <ContextMenu.Item className="sidebar-menu-item" onClick={() => performFileAction('open')}>
              <ExternalLink size={13} />
              <span>파일 열기</span>
            </ContextMenu.Item>
            <ContextMenu.Item className="sidebar-menu-item" onClick={() => performFileAction('reveal')}>
              <FolderOpen size={13} />
              <span>{window.desktop.platform === 'darwin' ? 'Finder에서 보기' : '파일 탐색기에서 보기'}</span>
            </ContextMenu.Item>
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  )
}
