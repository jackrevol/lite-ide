import { useEffect, useRef, useState } from 'react'
import type {
  AppInfo,
  AppSettings,
  CodexStatus,
  Project,
  ProjectDefaults,
} from '../../../shared/types'
import { validSessionTabRetentionDays } from '../../../shared/session-tabs'
import { Button } from './ui/button'
import { UpdatePanel } from './UpdatePanel'
import { BaseBranchSelect, useBranches } from './BaseBranchSelect'
import { NotificationSettingsPanel } from './NotificationSettingsPanel'
import { BrowserSettingsPanel } from './BrowserSettingsPanel'
import { invalidAgentLimit, TaskAgentFields, taskAgentForm, taskAgentSettings } from './TaskAgentFields'

export const projectSettingsKey = (path: string) =>
  window.desktop.platform === 'win32' ? path.toLowerCase() : path
const emptyDefaults: ProjectDefaults = {
  baseRef: 'HEAD',
  model: '',
  effort: '',
}

export function SettingsDialog({
  projects,
  currentProject,
  initialTab = 'general',
  connection,
  theme,
  onTheme,
  onSessionTabRetentionDays,
  onClose,
}: {
  projects: Project[]
  currentProject: string
  initialTab?: 'general' | 'project'
  connection: CodexStatus
  theme: string
  onTheme: (theme: string) => void
  onSessionTabRetentionDays: (days: number) => void
  onClose: () => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const [tab, setTab] = useState<string>(initialTab)
  const [settings, setSettings] = useState<AppSettings | null>(null)
  const [retentionDraft, setRetentionDraft] = useState<string | null>(null)
  const retentionInput = retentionDraft ?? String(settings?.sessionTabRetentionDays ?? '')
  const retentionDays = retentionInput === '' ? NaN : Number(retentionInput)
  const [info, setInfo] = useState<AppInfo | null>(null)
  const [project, setProject] = useState(
    currentProject || projects[0]?.path || '',
  )
  const [defaults, setDefaults] = useState<ProjectDefaults>(emptyDefaults)
  const [agentForm, setAgentForm] = useState(() => taskAgentForm())
  const invalidLimit = invalidAgentLimit(agentForm)
  const branchList = useBranches(project)
  const invalidBaseRef =
    branchList.loading || !!branchList.error ||
    (defaults.baseRef !== 'HEAD' && !branchList.branches.includes(defaults.baseRef))
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const [loadError, setLoadError] = useState('')
  const [notice, setNotice] = useState('')
  const busy = useRef(false)
  const disposed = useRef(false)
  const selectedModel =
    connection.models.find((item) => item.id === defaults.model) ??
    (!defaults.model
      ? (connection.models.find((item) => item.isDefault) ??
        connection.models[0])
      : undefined)
  const missingModel =
    !!defaults.model &&
    !connection.models.some((item) => item.id === defaults.model)
  async function loadData() {
    setLoadError('')
    const [settingsResult, infoResult] = await Promise.allSettled([
      window.desktop.getSettings(),
      window.desktop.getAppInfo(),
    ])
    if (disposed.current) return
    if (settingsResult.status === 'fulfilled') setSettings(settingsResult.value)
    if (infoResult.status === 'fulfilled') setInfo(infoResult.value)
    setLoadError(
      [settingsResult, infoResult]
        .flatMap((result) =>
          result.status === 'rejected' ? [String(result.reason)] : [],
        )
        .join('\n'),
    )
  }
  useEffect(() => {
    dialog.current?.showModal()
    disposed.current = false
    void loadData()
    return () => {
      disposed.current = true
    }
  }, [])
  useEffect(() => {
    const next = settings?.projects[projectSettingsKey(project)] ?? emptyDefaults
    setDefaults(next)
    setAgentForm(taskAgentForm(next.agentSettings))
  }, [project, settings])
  async function saveSettings(update: () => Promise<AppSettings>, message: string) {
    if (busy.current || !settings) return false
    busy.current = true
    setPending(true)
    setError('')
    setNotice('')
    try {
      const next = await update()
      setSettings(next)
      onSessionTabRetentionDays(next.sessionTabRetentionDays)
      setNotice(message)
      return true
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
      return false
    } finally {
      busy.current = false
      setPending(false)
    }
  }
  function save(reset = false) {
    if (!project || (!reset && (invalidBaseRef || invalidLimit))) return
    return saveSettings(
      () => reset
        ? window.desktop.resetProjectSettings(project)
        : window.desktop.updateProjectSettings(project, { ...defaults, agentSettings: taskAgentSettings(agentForm) }),
      reset ? '이 프로젝트의 기본값을 초기화했습니다.' : '프로젝트 기본값을 저장했습니다. 다음 새 작업부터 적용됩니다.',
    )
  }
  async function saveRetention() {
    if (!validSessionTabRetentionDays(retentionDays)) return
    if (await saveSettings(() => window.desktop.updateSessionTabRetentionDays(retentionDays), '세션 탭 정리 기간을 저장했습니다.'))
      setRetentionDraft(null)
  }
  return (
    <dialog
      ref={dialog}
      className="form-dialog settings-dialog"
      aria-labelledby="settings-title"
      onCancel={(event) => {
        if (pending) event.preventDefault()
        else onClose()
      }}
    >
      <div className="settings-heading">
        <h2 id="settings-title">설정</h2>
        <Button variant="ghost" size="sm" disabled={pending} onClick={onClose}>
          닫기
        </Button>
      </div>
      <div role="tablist" aria-label="설정 분류" className="settings-tabs">
        {[
          ['general', '일반'],
          ['browser', '브라우저'],
          ['project', '프로젝트'],
          ['about', '프로그램 정보'],
        ].map(([id, label]) => (
          <button
            key={id}
            role="tab"
            aria-selected={tab === id}
            aria-controls={`settings-${id}`}
            id={`settings-tab-${id}`}
            disabled={pending}
            onClick={() => {
              setTab(id)
              setError('')
              setNotice('')
            }}
          >
            {label}
          </button>
        ))}
      </div>
      {loadError && (
        <div className="settings-load-error">
          <p role="alert">설정을 읽지 못했습니다. {loadError}</p>
          <Button size="sm" variant="outline" onClick={() => void loadData()}>
            다시 불러오기
          </Button>
        </div>
      )}
      <section
        role="tabpanel"
        id={`settings-${tab}`}
        aria-labelledby={`settings-tab-${tab}`}
        className={`settings-content settings-${tab}`}
      >
        {tab === 'general' && (
          <>
            <section className="settings-section">
              <h3>화면</h3>
              <div className="settings-display-fields">
                <label>
                  테마
                  <select
                    aria-label="설정 테마"
                    value={theme}
                    onChange={(event) => onTheme(event.target.value)}
                  >
                    <option value="dark">다크</option>
                    <option value="light">라이트</option>
                  </select>
                </label>
                {settings && <form className="settings-retention-form" onSubmit={(event) => {
                  event.preventDefault()
                  void saveRetention()
                }}>
                  <label>
                    자동 정리 기간 (일)
                    <input type="number" min="0" step="1" required value={retentionInput} disabled={pending}
                      aria-describedby="session-tab-retention-help"
                      onChange={(event) => { setRetentionDraft(event.target.value); setNotice(''); setError('') }} />
                  </label>
                  <Button type="submit" size="sm" disabled={pending || !validSessionTabRetentionDays(retentionDays) || retentionDays === settings.sessionTabRetentionDays}>
                    정리 기간 저장
                  </Button>
                </form>}
              </div>
              {settings && <p id="session-tab-retention-help">종료 후 설정한 기간이 지나면 세션 탭을 숨깁니다. 0일은 자동 정리를 끕니다.</p>}
            </section>
            {settings && <NotificationSettingsPanel initial={settings.notifications}
              onSaved={(notifications) => setSettings((current) => current && ({ ...current, notifications }))} />}
            <section className="settings-section">
              <h3>앱 업데이트</h3>
              <div className="settings-update">
                <UpdatePanel />
              </div>
            </section>
          </>
        )}
        {tab === 'browser' && settings && <BrowserSettingsPanel initial={settings.browser} onSaved={setSettings} />}
        {tab === 'project' && (
          <>
            <h3>새 작업 기본값</h3>
            <p>
              새 Worktree에 적용할 기준 브랜치와 Codex 설정입니다. 기존 작업은 유지됩니다.
            </p>
            {!projects.length ? (
              <p>프로젝트를 먼저 열어 주세요.</p>
            ) : (
              <form
                id="project-settings-form"
                onSubmit={(event) => {
                  event.preventDefault()
                  void save()
                }}
              >
                <fieldset disabled={pending || !settings}>
                  <label className="settings-inline-field">
                    프로젝트
                    <select
                      aria-label="설정 프로젝트"
                      value={project}
                      onChange={(event) => {
                        setProject(event.target.value)
                        setNotice('')
                        setError('')
                      }}
                    >
                      {projects.map((item) => (
                        <option key={item.path} value={item.path}>
                          {item.name} · {item.path}
                        </option>
                      ))}
                    </select>
                  </label>
                  <BaseBranchSelect
                    label="기본 기준 브랜치"
                    ariaLabel="기본 기준 브랜치"
                    value={defaults.baseRef}
                    onChange={(baseRef) => setDefaults({ ...defaults, baseRef })}
                    {...branchList}
                  />
                  <div className="settings-field-pair">
                    <label>
                      기본 모델
                      <select
                        aria-label="기본 모델"
                        value={defaults.model}
                        onChange={(event) => {
                          setDefaults({
                            ...defaults,
                            model: event.target.value,
                            effort: '',
                          })
                          if (!agentForm.model) setAgentForm({ ...agentForm, effort: '' })
                        }}
                      >
                        <option value="">Codex 기본 모델</option>
                        {missingModel && (
                          <option value={defaults.model}>
                            {defaults.model} (현재 사용 불가)
                          </option>
                        )}
                        {connection.models.map((item) => (
                          <option value={item.id} key={item.id}>
                            {item.name}
                          </option>
                        ))}
                      </select>
                    </label>
                    <label>
                      기본 추론 수준
                      <select
                        aria-label="기본 추론 수준"
                        value={defaults.effort}
                        onChange={(event) =>
                          setDefaults({ ...defaults, effort: event.target.value })
                        }
                      >
                        <option value="">모델 기본값</option>
                        {defaults.effort &&
                          !selectedModel?.efforts.includes(defaults.effort) && (
                            <option value={defaults.effort}>
                              {defaults.effort} (현재 확인 불가)
                            </option>
                          )}
                        {selectedModel?.efforts.map((effort) => (
                          <option value={effort} key={effort}>
                            {effort}
                          </option>
                        ))}
                      </select>
                    </label>
                  </div>
                  {missingModel && (
                    <p>
                      저장된 모델을 현재 연결에서 확인할 수 없습니다. 새 작업에서 사용 가능한 모델을 선택해 주세요.
                    </p>
                  )}
                  <TaskAgentFields value={agentForm} onChange={setAgentForm} models={connection.models} mainModel={selectedModel} />
                  {invalidLimit && <p role="alert">최대 동시 실행 수는 1 이상의 정수로 입력해 주세요.</p>}
                  <div className="settings-startup-heading">
                    <h3>Startup 스크립트</h3>
                    <span>선택 사항</span>
                  </div>
                  <label className="settings-inline-field">
                    스크립트 파일 경로
                    <input aria-label="Startup 스크립트 파일 경로" maxLength={4096} spellCheck={false} placeholder={window.desktop.platform === 'win32' ? 'scripts/startup.ps1' : 'scripts/startup.sh'} value={defaults.startupScriptPath ?? ''} onChange={(event) => setDefaults({ ...defaults, startupScriptPath: event.target.value })} />
                  </label>
                  {defaults.startupScript?.trim() && !defaults.startupScriptPath?.trim() && <details>
                    <summary>이전 초기화 명령을 레포의 스크립트 파일로 옮겨 주세요.</summary>
                    <p>이전 명령은 자동 실행되지 않습니다. 아래 내용을 파일로 저장하고 경로를 지정해 주세요.</p>
                    <pre>{defaults.startupScript}</pre>
                  </details>}
                  <label className="startup-auto-label">
                    <input type="checkbox" aria-label="새 Worktree Startup 자동 실행" checked={defaults.startupAutoRun !== false} onChange={(event) => setDefaults({ ...defaults, startupAutoRun: event.target.checked })} />
                    새 Worktree에서 자동 실행 후 에이전트 시작
                  </label>
                  <details className="settings-help">
                    <summary>스크립트 실행 방법과 주의 사항</summary>
                    <p>스크립트 파일을 레포에 추가하고 커밋해 주세요. 새 Worktree의 작업 폴더에서 실행하며, 성공하면 Codex를 시작합니다. Windows는 .ps1 또는 .sh(Git Bash 필요), macOS는 .sh 파일을 사용합니다.</p>
                    {window.desktop.platform === 'win32' && <p>Windows PowerShell에서 한글을 사용하는 .ps1 파일은 UTF-8 with BOM으로 저장해 주세요.</p>}
                    <p>자동 실행을 끄면 바로 에이전트를 시작합니다. 작업 화면의 Startup에서 수동 실행·중지·로그 확인을 할 수 있습니다. 복원한 작업에서는 자동으로 다시 실행하지 않습니다.</p>
                  </details>
                </fieldset>
              </form>
            )}
          </>
        )}
        {tab === 'about' && (
          <>
            <h3>{info?.name ?? '프로그램 정보'}</h3>
            {info && (
              <dl className="app-info">
                {[
                  ['이름', info.name],
                  ['버전', info.version],
                  [
                    '빌드 날짜 (UTC)',
                    info.buildTime
                      ? `${info.buildTime} (UTC)`
                      : '개발 실행 · 빌드 날짜 없음',
                  ],
                  ['Git 주소', info.repositoryUrl],
                  ['Git commit', info.commit ?? '확인 불가'],
                  [
                    '소스 상태',
                    info.dirty === null
                      ? '확인 불가'
                      : info.dirty
                        ? '빌드 당시 미커밋 변경 있음'
                        : '빌드 당시 변경 없음',
                  ],
                  ['운영체제 / 아키텍처', `${info.platform} / ${info.arch}`],
                  [
                    'Electron / Node.js',
                    `${info.electronVersion} / ${info.nodeVersion}`,
                  ],
                  ['실행 환경', info.packaged ? '배포 앱' : '개발 실행'],
                ].map(([label, value]) => (
                  <div key={label}>
                    <dt>{label}</dt>
                    <dd>{value}</dd>
                  </div>
                ))}
              </dl>
            )}
            <div className="dialog-actions">
              <Button
                variant="outline"
                disabled={!info}
                onClick={() =>
                  void window.desktop
                    .copyAppInfo()
                    .then(() => setNotice('프로그램 정보를 복사했습니다.'))
                    .catch((cause) => setError(String(cause)))
                }
              >
                정보 복사
              </Button>
              <Button
                disabled={!info}
                onClick={() =>
                  info &&
                  void window.desktop
                    .openLink(info.repositoryUrl)
                    .catch((cause) => setError(String(cause)))
                }
              >
                GitHub 열기
              </Button>
            </div>
          </>
        )}
      </section>
      {(error || notice || (tab === 'project' && projects.length > 0)) && (
        <footer className="settings-footer">
          {error && <p role="alert">{error}</p>}
          {notice && <p role="status">{notice}</p>}
          {tab === 'project' && projects.length > 0 && <div className="dialog-actions">
            <Button type="button" variant="outline" size="sm" disabled={pending || !settings} onClick={() => void save(true)}>
              프로젝트 기본값 초기화
            </Button>
            <Button type="submit" form="project-settings-form" size="sm" disabled={pending || !settings || invalidBaseRef || invalidLimit}>
              {pending ? '저장 중…' : '저장'}
            </Button>
          </div>}
        </footer>
      )}
    </dialog>
  )
}
