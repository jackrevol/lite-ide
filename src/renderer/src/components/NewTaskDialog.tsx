import { useEffect, useRef, useState, type ClipboardEvent } from 'react'
import type { TerminalSnapshot, CodexStatus, Project, TaskAgentSettings, Worktree } from '../../../shared/types'
import type { WorkspaceTask } from '../lib/workspace-state'
import { Button } from './ui/button'
import { BaseBranchSelect, useBranches } from './BaseBranchSelect'
import { AttachmentControls } from './AttachmentControls'
import { clipboardFiles, useTerminalAttachments } from '../lib/use-terminal-attachments'
import { invalidAgentLimit, TaskAgentFields, taskAgentForm, taskAgentSettings } from './TaskAgentFields'

export function NewTaskDialog({
  project,
  worktrees,
  connection,
  checkingModels,
  initialModel,
  initialEffort,
  initialAgentSettings,
  initialBaseRef,
  onManageBaseBranch,
  onCreate,
  onClose,
}: {
  project: Project
  worktrees: Worktree[]
  connection: CodexStatus
  checkingModels: boolean
  initialModel: string
  initialEffort: string
  initialAgentSettings?: TaskAgentSettings
  initialBaseRef: string
  onManageBaseBranch: () => void
  onCreate: (task: WorkspaceTask) => Promise<void>
  onClose: () => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const [name, setName] = useState('')
  const [purpose, setPurpose] = useState('')
  const [requirements, setRequirements] = useState('')
  const requirementsInput = useRef<HTMLTextAreaElement>(null)
  const requirementsSelection = useRef({ start: 0, end: 0 })
  const advancedSettings = useRef<HTMLDetailsElement>(null)
  const attachmentTarget = useRef<TerminalSnapshot | null>({ taskId: crypto.randomUUID(), generation: 'initial',
    kind: 'codex', running: true, workspace: project.path, output: '', sequence: 0, cols: 80, rows: 24 })
  const attachments = useTerminalAttachments(attachmentTarget, true, (attachment) => {
    const { start, end } = requirementsSelection.current
    requirementsSelection.current = { start: start + attachment.reference.length, end: start + attachment.reference.length }
    setRequirements((previous) => previous.slice(0, start) + attachment.reference + previous.slice(end))
    requestAnimationFrame(() => {
      requirementsInput.current?.focus()
      requirementsInput.current?.setSelectionRange(requirementsSelection.current.start, requirementsSelection.current.end)
    })
  })
  const attachmentActions = useRef(attachments)
  attachmentActions.current = attachments
  const retained = useRef(false)
  const files = attachments.drafts.flatMap((draft) => draft.attachment ? [draft.attachment] : [])
  const prompt = [
    purpose.trim() && `## 목적\n${purpose.trim()}`,
    requirements.trim() && `## 요구사항\n${requirements.trim()}`,
  ].filter(Boolean).join('\n\n')
  const hasRequest = !!prompt
  const attachmentsReady = attachments.drafts.every((draft) => draft.phase === 'ready')
  useEffect(() => () => {
    if (!retained.current) for (const draft of attachmentActions.current.draftsRef.current) void attachmentActions.current.remove(draft.id)
  }, [])
  const [branch, setBranch] = useState(
    () =>
      `task/${new Date().toISOString().slice(0, 10)}-${crypto.randomUUID().slice(0, 8)}`,
  )
  const [model, setModel] = useState(initialModel)
  const [effort, setEffort] = useState(initialEffort)
  const [agentForm, setAgentForm] = useState(() => taskAgentForm(initialAgentSettings))
  const [baseRef, setBaseRef] = useState(initialBaseRef)
  const branchList = useBranches(project.path)
  const invalidBaseRef = branchList.loading || !!branchList.error ||
    (baseRef !== 'HEAD' && !branchList.branches.includes(baseRef))
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const created = useRef<WorkspaceTask | null>(null)
  const submitting = useRef(false)
  const selectedModel = model
    ? connection.models.find((item) => item.id === model)
    : connection.models.find((item) => item.isDefault) ?? connection.models[0]
  const modelId = model || selectedModel?.id || ''
  const effortValue = effort || (selectedModel?.efforts.includes(selectedModel.defaultEffort) ? selectedModel.defaultEffort : '')
  const invalidModel = !!model && !selectedModel
  const invalidEffort =
    !!effort && !!selectedModel && !selectedModel.efforts.includes(effort)
  const delegated = agentForm.style === 'delegated'
  const subagentModel = agentForm.model ? connection.models.find((item) => item.id === agentForm.model) : selectedModel
  const invalidSubagentSettings = delegated && (
    (!!agentForm.model && !subagentModel) ||
    (!!agentForm.effort && !subagentModel?.efforts.includes(agentForm.effort)) ||
    invalidAgentLimit(agentForm)
  )
  useEffect(() => {
    dialog.current?.showModal()
  }, [])
  function addRequirementFiles(files: File[]) {
    if (!files.length || submitting.current || created.current) return
    if (advancedSettings.current) advancedSettings.current.open = true
    void attachments.addFiles(files)
  }

  function pasteRequirementFiles(event: ClipboardEvent<HTMLElement>) {
    if (submitting.current || created.current) return
    const files = clipboardFiles(event.clipboardData)
    if (!files.length && event.clipboardData.getData('text/plain')) return
    event.preventDefault()
    if (event.currentTarget === requirementsInput.current && !requirementsInput.current.readOnly) {
      requirementsSelection.current = {
        start: requirementsInput.current.selectionStart,
        end: requirementsInput.current.selectionEnd,
      }
    }
    if (files.length) addRequirementFiles(files)
    else {
      if (advancedSettings.current) advancedSettings.current.open = true
      void attachments.pasteClipboard()
    }
  }

  async function submit() {
    if (submitting.current || !attachmentsReady || invalidSubagentSettings || (!created.current && invalidBaseRef)) return
    submitting.current = true
    setPending(true)
    setError('')
    try {
      if (!created.current) {
        const tree = await window.desktop.createWorktree(
          project.path,
          branch.trim(),
          baseRef,
        )
        const target = tree.path
        created.current = {
          id: attachmentTarget.current!.taskId,
          project: project.path,
          path: target,
          branch: tree.branch,
          name: name.trim() || tree.branch,
          model: modelId,
          effort: effortValue,
          agentSettings: taskAgentSettings(agentForm, modelId),
          terminalKind: 'codex',
          initialPrompt: prompt || undefined,
        }
      }
      if (files.length && !retained.current) {
        await window.desktop.retainInitialAttachments({ taskId: attachmentTarget.current!.taskId, generation: 'initial', ids: files.map((file) => file.id) })
        retained.current = true
      }
      await onCreate(created.current)
      onClose()
    } catch (cause) {
      setError(
        `${created.current ? '작업 공간과 입력 내용을 보존했습니다. 다시 시도하면 같은 작업에서 시작합니다. ' : ''}${cause instanceof Error ? cause.message : String(cause)}`,
      )
    } finally {
      submitting.current = false
      setPending(false)
    }
  }
  return (
    <dialog
      ref={dialog}
      className="form-dialog new-task-dialog"
      aria-labelledby="new-task-title"
      onCancel={(event) => {
        if (pending) event.preventDefault()
        else onClose()
      }}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault()
          void submit()
        }}
      >
        <h2 id="new-task-title">새 작업</h2>
        <p title={project.path}>{project.name}에서 작업을 시작합니다.</p>
        <fieldset disabled={pending || !!created.current}>
          <label>
            작업 이름
            <input
              aria-label="새 작업 이름"
              placeholder="선택 사항"
              value={name}
              onChange={(event) => setName(event.target.value)}
              maxLength={100}
            />
          </label>
          <div className="task-model-fields">
            <label>
              메인 에이전트 모델
              <select
                aria-label="메인 에이전트 모델"
                value={modelId}
                disabled={!connection.models.length}
                onChange={(event) => {
                  const next = connection.models.find(
                    (item) => item.id === event.target.value,
                  )
                  setModel(event.target.value)
                  setEffort(next?.defaultEffort ?? '')
                }}
              >
                {!connection.models.length && (
                  <option value="">{checkingModels ? '모델 목록 확인 중…' : '연결 후 선택'}</option>
                )}
                {invalidModel && (
                  <option value={model}>{model} ({checkingModels ? '확인 중' : '현재 사용 불가'})</option>
                )}
                {connection.models.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.name}
                  </option>
                ))}
              </select>
            </label>
            <label>
              메인 에이전트 추론 수준
              <select
                aria-label="메인 에이전트 추론 수준"
                value={effortValue}
                disabled={
                  !selectedModel ||
                  (!selectedModel.efforts.length && !invalidEffort)
                }
                onChange={(event) => setEffort(event.target.value)}
              >
                {!selectedModel?.efforts.length && (
                  <option value="">기본값</option>
                )}
                {invalidEffort && (
                  <option value={effort}>{effort} ({checkingModels ? '확인 중' : '현재 사용 불가'})</option>
                )}
                {selectedModel?.efforts.map((item) => (
                  <option key={item} value={item}>
                    {item}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <label>
            목적
            <textarea
              placeholder="이 작업으로 어떤 결과를 얻고 싶은지 적어 주세요."
              value={purpose}
              onChange={(event) => setPurpose(event.target.value)}
              rows={2}
            />
          </label>
          <label>
            요구사항
            <textarea
              ref={requirementsInput}
              readOnly={attachments.drafts.some((draft) => draft.phase === 'loading')}
              placeholder="작업 범위, 지켜야 할 조건, 완료 기준을 적어 주세요."
              value={requirements}
              onChange={(event) => {
                setRequirements(event.target.value)
                requirementsSelection.current = {
                  start: event.target.selectionStart,
                  end: event.target.selectionEnd,
                }
              }}
              onSelect={(event) => {
                if (!event.currentTarget.readOnly) {
                  requirementsSelection.current = {
                    start: event.currentTarget.selectionStart,
                    end: event.currentTarget.selectionEnd,
                  }
                }
              }}
              onPaste={pasteRequirementFiles}
              onDragOver={(event) => {
                if (event.dataTransfer.types.includes('Files')) event.preventDefault()
              }}
              onDrop={(event) => {
                const files = Array.from(event.dataTransfer.files)
                if (files.length) {
                  event.preventDefault()
                  addRequirementFiles(files)
                }
              }}
              rows={4}
            />
          </label>
          <details ref={advancedSettings} className="new-task-advanced">
            <summary>고급 설정</summary>
            <div className="new-task-advanced-fields">
              <TaskAgentFields value={agentForm} onChange={setAgentForm} models={connection.models} mainModel={selectedModel} />
              <p>
                선택한 기준 브랜치의 최신 형상을 확인한 뒤 작업 전용 브랜치와 폴더를 생성합니다.
              </p>
              <BaseBranchSelect
                label="기준 브랜치"
                ariaLabel="이번 작업 기준 브랜치"
                value={baseRef}
                onChange={setBaseRef}
                {...branchList}
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={onManageBaseBranch}
              >
                프로젝트 기본값 관리
              </Button>
              <label>
                새 브랜치 이름
                <input
                  aria-label="새 브랜치 이름"
                  value={branch}
                  onChange={(event) => setBranch(event.target.value)}
                  required
                  maxLength={100}
                />
              </label>
              <div
                onDragOver={(event) => {
                  if (event.dataTransfer.types.includes('Files')) event.preventDefault()
                }}
                onDrop={(event) => {
                  event.preventDefault()
                  addRequirementFiles(Array.from(event.dataTransfer.files))
                }}
                onPaste={pasteRequirementFiles}
              >
                <AttachmentControls attachments={attachments} disabled={pending || !!created.current} onInserted={() => {}} />
              </div>
            </div>
          </details>
        </fieldset>
        {!created.current && !branchList.loading && invalidBaseRef && (
          <p className="new-task-branch-warning" role="alert">
            고급 설정에서 기준 브랜치를 확인해 주세요.
          </p>
        )}
        {error && <p role="alert">{error}</p>}
        {checkingModels && (invalidModel || invalidEffort || !connection.models.length) && (
          <p role="status">Codex 모델 목록을 확인하고 있습니다.</p>
        )}
        {!checkingModels && (invalidModel || invalidEffort) && (
          <p role="alert">
            프로젝트 기본 모델 또는 추론 수준을 현재 사용할 수 없습니다. 연결을
            확인하거나 이번 작업에 사용할 값을 선택해 주세요.
          </p>
        )}
        {invalidSubagentSettings && (
          <p role="alert">고급 설정에서 서브에이전트 모델, 추론 수준 및 최대 동시 실행 수를 확인해 주세요.</p>
        )}
        {hasRequest &&
          (!connection.connected || !connection.authenticated) && (
            <p>Codex 연결과 로그인을 완료한 후 요청을 시작할 수 있습니다.</p>
          )}
        <div className="dialog-actions">
          <Button
            type="button"
            variant="ghost"
            disabled={pending}
            onClick={onClose}
          >
            {created.current ? '닫기' : '취소'}
          </Button>
          <Button
            type="submit"
            disabled={
              pending ||
              !attachmentsReady ||
              invalidModel ||
              invalidEffort ||
              invalidSubagentSettings ||
              !branch.trim() ||
              !worktrees.length ||
              (!created.current && invalidBaseRef) ||
              (hasRequest &&
                (!connection.connected || !connection.authenticated))
            }
          >
            {pending
              ? '시작 중…'
              : created.current
                ? '다시 시도'
                : hasRequest
                  ? '만들고 시작'
                  : '만들기'}
          </Button>
        </div>
      </form>
    </dialog>
  )
}
