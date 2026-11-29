import { ContextMenu } from '@base-ui/react/context-menu'
import { ExternalLink, FolderOpen } from 'lucide-react'
import { useRef, useState, type ReactElement, type ReactNode } from 'react'
import type { WorktreeFileAction } from '../../../shared/types'

export function WorktreeEntryMenu({ workspace, label, list, children, onError }: {
  workspace: string
  label: string
  list: ReactElement
  children: ReactNode
  onError: (cause: unknown) => void
}) {
  const trigger = useRef<HTMLDivElement>(null)
  const menuRow = useRef<HTMLButtonElement>(null)
  const [directory, setDirectory] = useState(false)

  function perform(action: WorktreeFileAction) {
    const path = menuRow.current?.dataset.worktreeEntryPath
    if (path) void window.desktop.performFileAction(workspace, path, action).catch(onError)
  }

  return (
    <ContextMenu.Root key={workspace} onOpenChange={(open, details) => {
      if (!open) return
      const source = details.event.target
      const row = source instanceof Element ? source.closest<HTMLButtonElement>('button[data-worktree-entry-path]') : null
      if (!row || !trigger.current?.contains(row)) {
        details.cancel()
        return
      }
      menuRow.current = row
      setDirectory(row.dataset.worktreeEntryPath?.endsWith('/') === true)
    }}>
      <ContextMenu.Trigger render={list} ref={trigger} onKeyDown={(event) => {
        const row = event.target
        if (!(row instanceof HTMLButtonElement) || !row.dataset.worktreeEntryPath ||
          (event.key !== 'ContextMenu' && !(event.shiftKey && event.key === 'F10'))) return
        event.preventDefault()
        const { left, bottom } = row.getBoundingClientRect()
        row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: left, clientY: bottom }))
      }}>
        {children}
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="sidebar-menu-positioner">
          <ContextMenu.Popup className="sidebar-action-menu" aria-label={label} finalFocus={menuRow}>
            <ContextMenu.Item className="sidebar-menu-item" onClick={() => perform('open')}>
              {directory ? <FolderOpen size={13} /> : <ExternalLink size={13} />}
              <span>{directory ? '폴더 열기' : '파일 열기'}</span>
            </ContextMenu.Item>
            <ContextMenu.Item className="sidebar-menu-item" onClick={() => perform('reveal')}>
              <FolderOpen size={13} />
              <span>{window.desktop.platform === 'darwin' ? 'Finder에서 보기' : '파일 탐색기에서 보기'}</span>
            </ContextMenu.Item>
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  )
}
