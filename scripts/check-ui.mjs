import { _electron as electron } from 'playwright'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import {
  mkdtemp,
  mkdir,
  writeFile,
  readFile,
  readdir,
  realpath,
  stat,
  rm,
} from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { basename, join, resolve } from 'node:path'
const fixture = await realpath(
  await mkdtemp(join(tmpdir(), 'lite-ide-terminal-ui-')),
)
const project = join(fixture, '한글 project')
await mkdir(project)
const git = (...args) =>
  execFileSync('git', ['-C', project, ...args], {
    windowsHide: true,
    encoding: 'utf8',
  })
git('init', '--initial-branch=main')
await writeFile(join(project, 'hello.txt'), 'Hello from Lite IDE\n', 'utf8')
git('add', 'hello.txt')
git(
  '-c',
  'user.name=UI Test',
  '-c',
  'user.email=test@example.invalid',
  'commit',
  '-m',
  'fixture',
)
const baseCommit = git('rev-parse', 'HEAD').trim()
git('branch', 'settings-base')
await writeFile(join(project, 'newer.txt'), 'main에만 있는 파일\n', 'utf8')
git('add', 'newer.txt')
git('-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid',
  'commit', '-m', 'newer fixture')
await mkdir('artifacts', { recursive: true })
const usageHome = join(fixture, 'user-data', 'codex-home')
const usageToday = new Date()
const usagePreviousMonth = new Date(usageToday.getFullYear(), usageToday.getMonth(), 0, 12)
for (const [folder, id, date, model, input, output] of [
  ['sessions', 'current', usageToday, 'gpt-6.2-sol', 1_000_000, 0],
  ['archived_sessions', 'previous', usagePreviousMonth, 'gpt-6.2-astra', 0, 20_000],
]) {
  const path = join(usageHome, folder)
  await mkdir(path, { recursive: true })
  await writeFile(join(path, `rollout-${id}.jsonl`), [
    { type: 'session_meta', payload: { model_provider: 'openai' } },
    { type: 'turn_context', payload: { turn_id: id, model } },
    { type: 'token_usage_record', timestamp: date.toISOString(), payload: { turn_id: id, response_id: id,
      usage: { input_tokens: input, cached_input_tokens: 0, output_tokens: output } } },
  ].map((row) => JSON.stringify(row)).join('\n') + '\n', 'utf8')
}
const launch = (environment = {}) =>
  electron.launch({
    ...(process.env.LITE_IDE_TEST_EXECUTABLE
      ? { executablePath: process.env.LITE_IDE_TEST_EXECUTABLE, args: [] }
      : { args: [resolve('out/main/index.js')] }),
    env: {
      ...process.env,
      LITE_IDE_HEADLESS: '1',
      LITE_IDE_TEST_DATA: join(fixture, 'user-data'),
      LITE_IDE_TEST_CODEX: resolve('scripts/fixtures/codex-server.mjs'),
      LITE_IDE_TEST_TERMINAL: resolve('scripts/fixtures/codex-terminal.mjs'),
      LITE_IDE_TEST_NODE: process.execPath,
      ...environment,
    },
  })
let app = await launch()
let page
const errors = []
function observeErrors(page) {
  page.on('pageerror', (error) => errors.push(error.message))
  page.on('console', (message) => {
    if (/same key|unique.*key|duplicate.*key/i.test(message.text())) errors.push(message.text())
  })
}
const tasks = () =>
  page.evaluate(
    () => JSON.parse(localStorage.getItem('lite-ide.workspace.v3')).tasks,
  )
const snapshot = (id) =>
  page.evaluate((id) => window.desktop.terminalSnapshot(id), id)
async function readyTerminal() {
  await page.locator('.terminal-host[data-terminal-ready="true"]:visible').waitFor()
}
const tabGroup = (name) => page.getByRole('group', { name: '탭 그룹', exact: true })
  .getByRole('button', { name, exact: true })
const revealMenuLabel = process.platform === 'darwin' ? 'Finder에서 보기' : '파일 탐색기에서 보기'
async function withFileActionSpy(run) {
  await app.evaluate(({ shell }) => {
    globalThis.originalFileActions = { openPath: shell.openPath, showItemInFolder: shell.showItemInFolder }
    globalThis.fileActions = []
    shell.openPath = async (path) => { globalThis.fileActions.push(['open', path]); return '' }
    shell.showItemInFolder = (path) => { globalThis.fileActions.push(['reveal', path]) }
  })
  try {
    await run(() => app.evaluate(() => globalThis.fileActions))
  } finally {
    await app.evaluate(({ shell }) => {
      Object.assign(shell, globalThis.originalFileActions)
      delete globalThis.originalFileActions
      delete globalThis.fileActions
    })
  }
}
async function terminalText() {
  return page.locator('.xterm-accessibility-tree:visible').innerText()
}
async function checkTerminalWheel() {
  await command('/scrollback')
  await waitScreen('SCROLLBACK_100')
  const terminal = page.locator('.task-terminal-slot:not([hidden]) .terminal-host')
  const firstRow = terminal.locator('.xterm-accessibility-tree [aria-posinset]').first()
  const position = async () => Number(await firstRow.getAttribute('aria-posinset'))
  const bottom = await position()
  await terminal.hover()
  await page.mouse.wheel(0, -120)
  await until(async () => await position() < bottom, '휠로 터미널 출력 위로 이동')
  assert.ok(bottom - await position() >= 5, '휠 한 번에 최소 다섯 줄 이동')
  await page.mouse.wheel(0, 120)
  await until(async () => await position() === bottom, '휠로 터미널 출력 맨 아래 복귀')
}
async function checkTerminalLinks(task) {
  const folder = join(task.path, 'link-fixtures')
  await mkdir(folder)
  const image = join(folder, '예시 이미지.png')
  const document = join(folder, '회의 자료.pdf')
  const external = join(task.path, '..', `${basename(task.path)}-external.txt`)
  await Promise.all([
    writeFile(image, 'image fixture'),
    writeFile(document, 'document fixture'),
    writeFile(external, 'external document fixture'),
    writeFile(join(folder, 'example.cmd'), ''),
  ])
  await app.evaluate(({ shell }) => {
    globalThis.originalOpenExternal = shell.openExternal
    globalThis.openedTerminalLinks = []
    globalThis.originalOpenPath = shell.openPath
    globalThis.openedTerminalFiles = []
    shell.openExternal = async (url) => { globalThis.openedTerminalLinks.push(url) }
    shell.openPath = async (path) => { globalThis.openedTerminalFiles.push(path); return '' }
  })
  const opened = () => app.evaluate(() => globalThis.openedTerminalLinks)
  const openedFiles = () => app.evaluate(() => globalThis.openedTerminalFiles)
  const dialogs = []
  const dismissDialog = async (dialog) => {
    dialogs.push(dialog.type())
    await dialog.dismiss()
  }
  page.on('dialog', dismissDialog)
  try {
    await command('/links')
    const point = async (text, ratio = 0.5) => {
      await waitScreen(text)
      const row = page.locator('.xterm-accessibility-tree:visible > div').filter({ hasText: text })
      const { x, y, width, height } = await row.boundingBox()
      return { x: x + width * ratio, y: y + height / 2 }
    }
    const oscUrl = 'https://example.com/osc'
    const osc = await point('OSC hyperlink')
    await page.getByRole('button', { name: '설정', exact: true }).focus()
    await page.mouse.click(osc.x, osc.y)
    await until(async () => dialogs.length > 0 || (await opened()).includes(oscUrl), 'OSC 링크 한 번 클릭으로 열기')
    assert.deepEqual(dialogs, [], 'OSC 링크 클릭 시 확인창이 없어야 합니다.')
    const plainUrl = 'http://localhost:3000/plain?from=terminal'
    const plain = await point(plainUrl)
    const start = await point(plainUrl, 0.2)
    await page.mouse.move(start.x, start.y)
    await page.mouse.down()
    await page.mouse.move(plain.x, plain.y, { steps: 5 })
    await page.mouse.up()
    await page.mouse.click(plain.x, plain.y, { button: 'right' })
    assert.deepEqual(await opened(), [oscUrl])
    await page.mouse.click(plain.x, plain.y)
    await until(async () => dialogs.length > 0 || (await opened()).includes(plainUrl), '일반 URL 한 번 클릭으로 열기')
    assert.deepEqual(dialogs, [], '일반 URL 클릭 시 확인창이 없어야 합니다.')
    const local = await point('Local image hyperlink')
    await page.mouse.click(local.x, local.y)
    const imagePath = await realpath(image)
    await until(async () => (await openedFiles()).includes(imagePath), '파일 링크로 이미지 기본 앱 열기')
    const pdf = await point('.pdf:12', 0.76)
    await page.mouse.click(pdf.x, pdf.y)
    const documentPath = await realpath(document)
    await until(async () => (await openedFiles()).includes(documentPath), '한글과 공백이 있는 문서 경로 기본 앱 열기')
    const outside = await point('Outside file hyperlink')
    await page.mouse.click(outside.x, outside.y)
    const externalPath = await realpath(external)
    await until(async () => (await openedFiles()).includes(externalPath), 'Worktree 밖의 로컬 문서 링크 기본 앱 열기')
    const generation = (await snapshot(task.id)).generation
    for (const [path, error] of [
      ['file://server.example/share/report.pdf', /로컬 파일 링크만/],
      ['link-fixtures/example.cmd', /기본 앱으로 열 수 있는 파일 형식/],
    ]) {
      await assert.rejects(page.evaluate(({ taskId, generation, path }) =>
        window.desktop.openTerminalFile(taskId, generation, path), { taskId: task.id, generation, path }), error)
    }
    assert.deepEqual(await opened(), [oscUrl, plainUrl])
    assert.deepEqual(await openedFiles(), [imagePath, documentPath, externalPath])
    console.log('터미널 링크 검증 통과: 웹 링크, 이미지와 문서의 로컬 링크를 기본 앱으로 열고 원격 파일 경로와 실행 파일을 차단합니다.')
  } finally {
    page.off('dialog', dismissDialog)
    await app.evaluate(({ shell }) => {
      shell.openExternal = globalThis.originalOpenExternal
      shell.openPath = globalThis.originalOpenPath
      delete globalThis.originalOpenExternal
      delete globalThis.openedTerminalLinks
      delete globalThis.originalOpenPath
      delete globalThis.openedTerminalFiles
    })
    await Promise.all([rm(folder, { recursive: true }), rm(external)])
  }
}
async function checkFileAttachments(task) {
  const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=='
  const before = await snapshot(task.id)
  const target = { taskId: task.id, generation: before.generation }
  const area = page.locator('.task-terminal-slot:not([hidden]) .attachment-area')
  const picker = area.locator('input[type="file"]')
  const input = page.locator('[aria-label="작업 터미널 입력"]:visible')
  const ready = (count) => until(async () => {
    const files = await page.evaluate((target) => window.desktop.listAttachments(target), target)
    return files.length === count && files.every((file) => file.placed) && await area.getAttribute('aria-busy') === 'false'
  }, `첨부 ${count}개 삽입`)
  const type = async (text) => { await input.focus(); await page.keyboard.type(text) }
  await type('before ')
  await picker.setInputFiles({ name: '설명.md', mimeType: 'text/markdown', buffer: Buffer.from('# 첨부 설명\n<script>text only</script>') })
  await ready(1)
  await type(' between ')
  await picker.setInputFiles({ name: '한글 이미지.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') })
  await ready(2)
  assert.deepEqual(await area.getByRole('list', { name: '첨부 번호와 파일명' }).getByRole('listitem').allTextContents(), ['[파일#1] 설명.md', '[파일#2] 한글 이미지.png'])
  await type(' after')
  await waitOutput(task.id, 'before [파일#1] between [파일#2] after')
  const inserted = (await snapshot(task.id)).output
  assert.equal(inserted.includes('/attachments/'), false)
  assert.equal(inserted.includes('첨부 파일:'), false)
  assert.equal(await area.getByRole('button', { name: '입력에 추가', exact: true }).count(), 0)
  assert.equal(await area.locator('.attachment-card, .attachment-preview, .attachment-list').count(), 0)
  assert.equal(await area.getByRole('button', { name: '목록 닫기', exact: true }).count(), 0)
  await picker.setInputFiles({ name: '설명.md', mimeType: 'text/markdown', buffer: Buffer.from('# 첨부 설명\n<script>text only</script>') })
  await ready(2)
  await page.reload()
  await readyTerminal()
  await ready(2)
  assert.equal((await snapshot(task.id)).generation, before.generation)
  await page.screenshot({ path: 'artifacts/inline-attachments.png' })
  await input.focus()
  await page.keyboard.press('Enter')
  await waitOutput(task.id, 'FILE_ATTACHMENTS_READ:1')
  await waitOutput(task.id, 'IMAGE_FILES_READ:1')
  await ready(0)
  assert.equal(await area.getByRole('list', { name: '첨부 번호와 파일명' }).count(), 0)
  // Delete/Backspace로 번호를 지운 이미지는 모델 입력에서도 제외됩니다.
  await type('IGNORE_IMAGE ')
  await picker.setInputFiles({ name: '지울 이미지.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') })
  await ready(1)
  const [image] = await page.evaluate((target) => window.desktop.listAttachments(target), target)
  await input.focus()
  for (const char of image.reference) await page.keyboard.press('Backspace')
  await page.keyboard.press('Enter')
  await ready(0)
  await waitOutput(task.id, 'INLINE_COUNTS:0:0:IGNORE_IMAGE')
  // 업로드 실패는 전송을 막고, 재시도는 표시를 한 번만 넣습니다.
  await app.evaluate(({ ipcMain }) => {
    globalThis.originalAttachmentStage = ipcMain._invokeHandlers.get('attachments:stage')
    ipcMain.removeHandler('attachments:stage')
    ipcMain.handle('attachments:stage', () => { throw new Error('UPLOAD_RETRY_TEST') })
  })
  try {
    await picker.setInputFiles({ name: 'retry.json', mimeType: 'application/json', buffer: Buffer.from('{"ready":true}') })
    await area.getByRole('alert').filter({ hasText: 'UPLOAD_RETRY_TEST' }).waitFor()
    await input.focus(); await page.keyboard.press('Enter')
    await area.getByRole('alert').filter({ hasText: '준비 중이거나 실패한 파일' }).waitFor()
  } finally { await app.evaluate(({ ipcMain }) => { ipcMain.removeHandler('attachments:stage'); ipcMain.handle('attachments:stage', globalThis.originalAttachmentStage); delete globalThis.originalAttachmentStage }) }
  await area.getByRole('button', { name: 'retry.json 첨부 재시도' }).click()
  await ready(1)
  await input.focus(); await page.keyboard.press('Enter')
  await ready(0)
  // 준비 중에 입력한 문장은 표시 뒤로 보존합니다.
  await app.evaluate(({ ipcMain }) => {
    globalThis.originalAttachmentStage = ipcMain._invokeHandlers.get('attachments:stage')
    ipcMain.removeHandler('attachments:stage')
    ipcMain.handle('attachments:stage', async (...args) => {
      await new Promise((resolve) => setTimeout(resolve, 600))
      return globalThis.originalAttachmentStage(...args)
    })
  })
  try {
    await type('PENDING ')
    await picker.setInputFiles({ name: 'slow.txt', mimeType: 'text/plain', buffer: Buffer.from('slow') })
    await type(' queued text')
    await ready(1)
    const [slow] = await page.evaluate((target) => window.desktop.listAttachments(target), target)
    await waitOutput(task.id, `PENDING ${slow.reference} queued text`)
    await input.focus(); await page.keyboard.press('Enter')
    await ready(0)
  } finally { await app.evaluate(({ ipcMain }) => { ipcMain.removeHandler('attachments:stage'); ipcMain.handle('attachments:stage', globalThis.originalAttachmentStage); delete globalThis.originalAttachmentStage }) }
  await app.evaluate(({ clipboard, nativeImage }, png) => {
    globalThis.originalImageReader = clipboard.readImage
    clipboard.readImage = () => nativeImage.createFromBuffer(Buffer.from(png, 'base64'))
  }, png)
  try {
    await input.focus()
    await input.evaluate((textarea) => {
      textarea.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: new DataTransfer() }))
    })
    await page.keyboard.type(' clipboard tail')
    await ready(1)
    const [image] = await page.evaluate((target) => window.desktop.listAttachments(target), target)
    await waitOutput(task.id, `${image.reference} clipboard tail`)
    await input.focus(); await page.keyboard.press('Enter')
    await ready(0)
  } finally { await app.evaluate(({ clipboard }) => { clipboard.readImage = globalThis.originalImageReader; delete globalThis.originalImageReader }) }
  for (const type of ['drop', 'paste']) {
    await page.locator('.task-terminal-slot:not([hidden]) .terminal-host').evaluate((host, { type, png }) => {
      const data = new DataTransfer()
      data.items.add(new File([Uint8Array.from(atob(png), (char) => char.charCodeAt(0))], `${type}.png`, { type: 'image/png' }))
      host.dispatchEvent(type === 'drop' ? new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: data })
        : new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data }))
    }, { type, png })
    await ready(type === 'drop' ? 1 : 2)
  }
  await input.focus(); await page.keyboard.press('Enter')
  await waitOutput(task.id, 'IMAGE_FILES_READ:2')
  await ready(0)
  // 업로드 직후 새로고침되어 표시를 넣지 못했으면 복원 시 한 번만 삽입합니다.
  await app.evaluate(({ ipcMain }) => {
    globalThis.originalAttachmentPlace = ipcMain._invokeHandlers.get('attachments:place')
    ipcMain.removeHandler('attachments:place')
    ipcMain.handle('attachments:place', () => { throw new Error('INLINE_PLACE_RETRY') })
  })
  try {
    await picker.setInputFiles({ name: 'restore-inline.txt', mimeType: 'text/plain', buffer: Buffer.from('restore') })
    await area.getByRole('alert').filter({ hasText: 'INLINE_PLACE_RETRY' }).waitFor()
  } finally { await app.evaluate(({ ipcMain }) => { ipcMain.removeHandler('attachments:place'); ipcMain.handle('attachments:place', globalThis.originalAttachmentPlace); delete globalThis.originalAttachmentPlace }) }
  await page.reload(); await readyTerminal(); await ready(1)
  const [restored] = await page.evaluate((target) => window.desktop.listAttachments(target), target)
  assert.equal(restored.placed, true)
  await waitOutput(task.id, restored.reference)
  await input.focus(); await page.keyboard.press('Enter')
  await ready(0)
  await assert.rejects(page.evaluate((target) => window.desktop.stageAttachments({ ...target, generation: 'stale', files: [{ name: 'a.txt', data: new Uint8Array([65]) }] }), target), /변경되었거나 종료/)
  assert.equal((await snapshot(task.id)).generation, before.generation)
  console.log('파일·이미지 인라인 첨부 검증 통과: 문장 중간 번호 삽입, 경로·설명 미삽입, 원본 읽기, 이미지 표시 삭제 시 제외, 준비 중 입력 보존, 중복 방지, 재시도, 초안 복원.')
}
async function command(text) {
  await page.locator('[aria-label="작업 터미널 입력"]:visible').focus()
  await page.keyboard.type(text)
  await page.keyboard.press('Enter')
}
async function until(check, label) {
  const deadline = Date.now() + 20000
  while (Date.now() < deadline) {
    if (await check()) return
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(`대기 시간 초과: ${label}`)
}
async function waitOutput(id, text) {
  await until(async () => (await snapshot(id))?.output.includes(text), text)
}
async function waitScreen(text) {
  await page.waitForFunction(
    (text) =>
      document
        .querySelector('.task-terminal-slot:not([hidden]) .xterm-accessibility-tree')
        ?.textContent.includes(text),
    text,
    { timeout: 15000 },
  )
}
async function openTaskCreation() {
  await page
    .getByRole('button', { name: '한글 project 새 작업', exact: true })
    .click()
  await page.getByRole('dialog', { name: '새 작업', exact: true }).waitFor()
}
async function createDraftTask() {
  const count = (await tasks()).length
  await openTaskCreation()
  const dialog = page.getByRole('dialog', { name: '새 작업', exact: true })
  await dialog.getByRole('button', { name: '만들기', exact: true }).click()
  await dialog.waitFor({ state: 'detached' })
  await until(async () => (await tasks()).length === count + 1, '새 작업 저장')
  await readyTerminal()
}
async function taskAction(task, name) {
  const row = page
    .locator('.task-row')
    .and(page.getByTitle(task.path, { exact: true }))
    .locator('..')
  await row.locator('.row-action').click()
  await page.getByRole('menuitem', { name, exact: true }).click()
}
async function panelWidths() {
  return page
    .locator('.workspace-panel > .panel')
    .evaluateAll((panels) =>
      panels.map((panel) => panel.getBoundingClientRect().width),
    )
}
async function dragPanel(name, offset) {
  const bounds = await page
    .getByRole('separator', { name, exact: true })
    .boundingBox()
  const x = bounds.x + bounds.width / 2,
    y = bounds.y + bounds.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + offset, y, { steps: 8 })
  await page.mouse.up()
}
async function checkTitlebar(page, app) {
  const layout = await page.evaluate(() => {
    const header = document.querySelector('.app-header')
    const content = document.querySelector('.titlebar-content')
    const actions = document.querySelector('.titlebar-actions')
    const overlay = navigator.windowControlsOverlay?.getTitlebarAreaRect()
    return {
      top: header.getBoundingClientRect().top,
      height: header.getBoundingClientRect().height,
      workspaceTop: document
        .querySelector('.workspace-layout')
        .getBoundingClientRect().top,
      drag: getComputedStyle(header).getPropertyValue('-webkit-app-region'),
      actionsDrag:
        getComputedStyle(actions).getPropertyValue('-webkit-app-region'),
      contentLeft: content.getBoundingClientRect().left,
      contentRight: content.getBoundingClientRect().right,
      actionsRight: actions.getBoundingClientRect().right,
      overlay: overlay ? { x: overlay.x, width: overlay.width } : null,
      platform: window.desktop.platform,
    }
  })
  assert.equal(layout.top, 0)
  assert.equal(layout.height, 43)
  assert.equal(layout.workspaceTop, 43)
  assert.equal(layout.drag, 'drag')
  assert.equal(layout.actionsDrag, 'no-drag')
  assert.ok(layout.actionsRight <= layout.contentRight)
  if (layout.overlay?.width > 0) {
    assert.ok(layout.contentLeft >= layout.overlay.x)
    assert.ok(
      layout.contentRight <= layout.overlay.x + layout.overlay.width + 1,
    )
  }
  const native = await app.evaluate(({ BrowserWindow }) => {
    const win = BrowserWindow.getAllWindows()[0]
    return {
      minimizable: win.isMinimizable(),
      maximizable: win.isMaximizable(),
      closable: win.isClosable(),
      visible: win.isVisible(),
      menu: win.isMenuBarVisible(),
      topInset: win.getContentBounds().y - win.getBounds().y,
    }
  })
  assert.equal(
    native.minimizable && native.maximizable && native.closable,
    true,
  )
  assert.equal(native.visible, false)
  if (layout.platform === 'win32') {
    assert.equal(native.menu, false)
    assert.ok(
      native.topInset < 20,
      `기본 제목 표시줄이 남아 있습니다: ${native.topInset}px`,
    )
  }
}
try {
  page = await app.firstWindow()
  observeErrors(page)
  page.setDefaultTimeout(15000)
  if (process.argv.includes('--compare-native')) {
    const { compareNative } = await import('../native/compare.mjs')
    await compareNative({ app, page, task: await setupFocusedTerminal(), snapshot, command, waitScreen, until })
    assert.deepEqual(errors, [])
  } else if (process.argv.includes('--repository-only')) {
    const first = await setupFocusedTerminal()
    await createDraftTask()
    const second = (await tasks()).find((task) => task.id !== first.id)
    await page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).click()
    await readyTerminal()
    await mkdir(join(first.path, 'src', 'nested'), { recursive: true })
    await writeFile(join(first.path, 'src', 'nested', '한글.ts'), 'repository UI\n', 'utf8')
    await page.getByRole('button', { name: '변경 사항 새로고침', exact: true }).click()
    await page.getByRole('treeitem', { name: 'src/nested/한글.ts', exact: true }).click()
    await checkRepositoryTree(first, second)
    assert.deepEqual(errors, [])
    assert.equal(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible()), false)
  } else if (process.argv.includes('--settings-only')) {
    await setupFocusedTerminal()
    await checkSettingsLayout()
    await page.getByRole('button', { name: '설정', exact: true }).click()
    const settings = page.getByRole('dialog', { name: '설정', exact: true })
    await checkBrowserSettings(settings)
    await settings.getByRole('button', { name: '닫기', exact: true }).click()
    assert.deepEqual(errors, [])
    assert.equal(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible()), false)
    console.log('설정 화면 숨김 UI 검증 통과')
  } else if (process.argv.includes('--links-only')) {
    const task = await setupFocusedTerminal()
    await checkTerminalLinks(task)
    assert.deepEqual(errors, [])
    assert.equal(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible()), false)
  } else if (process.argv.includes('--attachments-only')) {
    const task = await setupFocusedTerminal()
    await checkFileAttachments(task)
    await openTaskCreation()
    const initialDialog = page.getByRole('dialog', { name: '새 작업', exact: true })
    const requirements = initialDialog.getByRole('textbox', { name: '요구사항', exact: true })
    await requirements.fill('INITIAL ')
    await initialDialog.getByText('고급 설정', { exact: true }).click()
    const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=='
    await initialDialog.locator('input[type="file"]').setInputFiles([
      { name: 'initial.md', mimeType: 'text/markdown', buffer: Buffer.from('initial') },
      { name: 'initial.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') },
    ])
    await until(async () => await requirements.inputValue() === 'INITIAL [파일#1][파일#2]', '요구사항 문장 속 파일·이미지 삽입')
    await requirements.fill('')
    await until(async () => await initialDialog.getByRole('button', { name: '만들기', exact: true }).isEnabled(), '표시 삭제 후 초안 생성 선택')
    await initialDialog.getByRole('button', { name: '취소', exact: true }).click()
    await initialDialog.waitFor({ state: 'detached' })
    assert.deepEqual(errors, [])
    assert.equal(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible()), false)
  } else if (process.argv.includes('--cursor-only') || process.argv.includes('--compact-only')) {
    const task = await setupFocusedTerminal()
    if (process.argv.includes('--compact-only')) {
      await command('/child')
      await waitOutput(task.id, 'CHILD_PID:')
      await page.getByRole('button', { name: '프로세스', exact: true }).click()
      await page.locator('.process-table').waitFor()
      await checkCompactProcessLayout(task)
    } else {
      await checkRemoteCursor()
      await checkMiddleInsertion(task)
    }
    assert.deepEqual(errors, [])
    assert.equal(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible()), false)
    console.log('focused 숨김 UI 검증 통과')
  } else {
  await page
    .getByRole('heading', { name: '작업 터미널을 시작하세요' })
    .waitFor()
  await checkTitlebar(page, app)
  const widths = await panelWidths()
  await dragPanel('프로젝트 패널 크기 조절', 45)
  assert.ok((await panelWidths())[0] > widths[0] + 35)
  await page
    .getByRole('separator', { name: '프로젝트 패널 크기 조절' })
    .press('ArrowLeft')
  const savedWidths = await panelWidths()
  await checkUsageReconnect()
  await page
    .getByRole('heading', { name: '작업 터미널을 시작하세요' })
    .waitFor()
  const restoredWidths = await panelWidths()
  assert.ok(
    restoredWidths.every(
      (value, index) => Math.abs(value - savedWidths[index]) < 2,
    ),
  )
  await app.evaluate(({ dialog }, path) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] })
  }, project)
  await page
    .getByRole('button', { name: '프로젝트 열기', exact: true })
    .first()
    .click()
  await page.getByRole('button', { name: '로컬 폴더 열기' }).click()
  await page
    .locator('.project-name')
    .filter({ hasText: '한글 project' })
    .waitFor()
  await checkNewTaskModelRefresh()
  await assert.rejects(
    page.evaluate(
      (workspace) =>
        window.desktop.openTerminal({
          taskId: 'root',
          workspace,
          kind: 'shell',
          cols: 80,
          rows: 24,
        }),
      project,
    ),
    /Worktree/,
  )
  await page.getByRole('button', { name: '한글 project 기준 브랜치 관리', exact: true }).click()
  const projectSettings = page.getByRole('dialog', { name: '설정', exact: true })
  assert.equal(await projectSettings.getByRole('tab', { name: '프로젝트', exact: true })
    .getAttribute('aria-selected'), 'true')
  assert.equal(await projectSettings.getByRole('combobox', { name: '설정 프로젝트' })
    .inputValue(), project)
  const defaultBase = projectSettings.getByRole('combobox', { name: '기본 기준 브랜치', exact: true })
  await until(() => defaultBase.isEnabled(), '기준 브랜치 로딩')
  git('branch', 'refresh-base')
  git('update-ref', 'refs/remotes/origin/refresh-base', baseCommit)
  await projectSettings.getByRole('button', { name: '브랜치 목록 새로고침' }).click()
  await until(() => defaultBase.isEnabled(), '기준 브랜치 새로고침')
  await until(async () => await defaultBase.locator('option[value="refs/heads/refresh-base"]').count() === 1, '추가한 브랜치 반영')
  assert.equal(await defaultBase.locator('optgroup[label="로컬 브랜치"] option[value="refs/heads/refresh-base"]').count(), 1)
  assert.equal(await defaultBase.locator('optgroup[label="원격 브랜치"] option[value="refs/remotes/origin/refresh-base"]').count(), 1)
  await defaultBase.selectOption('refs/heads/refresh-base')
  git('branch', '-D', 'refresh-base')
  await projectSettings.getByRole('button', { name: '브랜치 목록 새로고침' }).click()
  await projectSettings.getByText('저장된 기준 브랜치가 없습니다. 사용할 브랜치를 다시 선택해 주세요.', { exact: true }).waitFor()
  assert.equal(await projectSettings.getByRole('button', { name: '저장', exact: true }).isDisabled(), true)
  // 조회 실패를 표시하고 새로고침으로 복구하며 편집 중인 선택은 보존합니다.
  await app.evaluate(({ ipcMain }) => {
    globalThis.originalBranches = ipcMain._invokeHandlers.get('repository:branches')
    ipcMain.removeHandler('repository:branches')
    ipcMain.handle('repository:branches', () => { throw new Error('BRANCH_LOAD_FAILURE') })
  })
  try {
    await projectSettings.getByRole('button', { name: '브랜치 목록 새로고침' }).click()
    await projectSettings.getByRole('alert').filter({ hasText: 'BRANCH_LOAD_FAILURE' }).waitFor()
    assert.equal(await projectSettings.getByRole('button', { name: '저장', exact: true }).isDisabled(), true)
    assert.equal(await defaultBase.inputValue(), 'refs/heads/refresh-base')
  } finally {
    await app.evaluate(({ ipcMain }) => {
      ipcMain.removeHandler('repository:branches')
      ipcMain.handle('repository:branches', globalThis.originalBranches)
      delete globalThis.originalBranches
    })
  }
  await projectSettings.getByRole('button', { name: '브랜치 목록 새로고침' }).click()
  await until(() => defaultBase.isEnabled(), '브랜치 조회 실패 복구')
  await projectSettings
    .getByRole('combobox', { name: '기본 기준 브랜치', exact: true })
    .selectOption('refs/heads/settings-base')
  const projectStyle = projectSettings.getByRole('combobox', { name: '작업 스타일', exact: true })
  const projectSubagentModel = projectSettings.getByRole('combobox', { name: '서브에이전트 모델', exact: true })
  const projectSubagentEffort = projectSettings.getByRole('combobox', { name: '서브에이전트 추론 수준', exact: true })
  const projectSubagentLimit = projectSettings.getByRole('spinbutton', { name: '서브에이전트 최대 동시 실행 수', exact: true })
  assert.equal(await projectStyle.inputValue(), 'single')
  await projectStyle.selectOption('delegated')
  await projectSubagentModel.selectOption('fixture-model-alt')
  await projectSubagentEffort.selectOption('high')
  await projectSubagentLimit.fill('0')
  assert.equal(await projectSettings.getByRole('button', { name: '저장', exact: true }).isDisabled(), true)
  await projectSubagentLimit.fill('3')
  await projectSettings.getByRole('button', { name: '저장', exact: true }).click()
  await projectSettings.getByText(
    '프로젝트 기본값을 저장했습니다. 다음 새 작업부터 적용됩니다.',
    { exact: true },
  ).waitFor()
  await projectSettings.getByRole('button', { name: '닫기', exact: true }).click()
  const worktreesBefore = git('worktree', 'list', '--porcelain')
  await openTaskCreation()
  const creation = page.getByRole('dialog', { name: '새 작업', exact: true })
  const baseBranch = creation.getByRole('combobox', {
    name: '이번 작업 기준 브랜치', exact: true,
    includeHidden: true,
  })
  assert.equal(await creation.getByRole('textbox', { name: '목적', exact: true }).isVisible(), true)
  assert.equal(await creation.getByRole('textbox', { name: '요구사항', exact: true }).isVisible(), true)
  assert.equal(await creation.getByRole('textbox', { name: '새 작업 이름', exact: true }).isVisible(), true)
  assert.equal(await creation.getByRole('combobox', { name: '메인 에이전트 모델', exact: true }).isVisible(), true)
  assert.equal(await creation.getByRole('combobox', { name: '메인 에이전트 추론 수준', exact: true }).isVisible(), true)
  assert.equal(await baseBranch.isVisible(), false)
  const advanced = creation.getByText('고급 설정', { exact: true })
  await advanced.press('Enter')
  assert.equal(await baseBranch.isVisible(), true)
  assert.equal(await baseBranch.inputValue(), 'refs/heads/settings-base')
  assert.equal((await tasks()).length, 0)
  await baseBranch.selectOption('refs/heads/main')
  await creation.getByRole('textbox', { name: '새 작업 이름', exact: true }).fill('작성 중인 작업')
  await creation.getByRole('textbox', { name: '요구사항', exact: true }).fill('입력 보존 확인')
  await creation.getByRole('textbox', { name: '목적', exact: true }).fill('작업 목표 보존 확인')
  await advanced.click()
  assert.equal(await baseBranch.isVisible(), false)
  await advanced.click()
  await creation.getByRole('button', { name: '프로젝트 기본값 관리', exact: true }).click()
  await projectSettings.waitFor()
  assert.equal(await projectSettings.getByRole('tab', { name: '프로젝트', exact: true })
    .getAttribute('aria-selected'), 'true')
  await until(async () => (await projectStyle.inputValue()) === 'delegated', '프로젝트 작업 스타일 다시 열기')
  assert.equal(await projectSubagentModel.inputValue(), 'fixture-model-alt')
  assert.equal(await projectSubagentEffort.inputValue(), 'high')
  assert.equal(await projectSubagentLimit.inputValue(), '3')
  await projectSettings.getByRole('button', { name: '닫기', exact: true }).click()
  assert.equal(await baseBranch.inputValue(), 'refs/heads/main')
  assert.equal(await creation.getByRole('textbox', { name: '새 작업 이름', exact: true }).inputValue(), '작성 중인 작업')
  assert.equal(await creation.getByRole('textbox', { name: '목적', exact: true }).inputValue(), '작업 목표 보존 확인')
  assert.equal(await creation.getByRole('textbox', { name: '요구사항', exact: true }).inputValue(), '입력 보존 확인')
  git('branch', 'task-refresh-base', baseCommit)
  await creation.getByRole('button', { name: '브랜치 목록 새로고침' }).click()
  await until(() => baseBranch.isEnabled(), '새 작업 브랜치 새로고침')
  await baseBranch.selectOption('refs/heads/task-refresh-base')
  git('branch', '-D', 'task-refresh-base')
  await creation.getByRole('button', { name: '브랜치 목록 새로고침' }).click()
  await creation.getByText('저장된 기준 브랜치가 없습니다. 사용할 브랜치를 다시 선택해 주세요.', { exact: true }).waitFor()
  assert.equal(await creation.getByRole('button', { name: '만들고 시작', exact: true }).isDisabled(), true)
  await creation.getByRole('button', { name: '취소', exact: true }).click()
  await creation.waitFor({ state: 'detached' })
  assert.equal(git('worktree', 'list', '--porcelain'), worktreesBefore)
  await createDraftTask()
  const first = (await tasks())[0]
  assert.equal(first.name, first.branch)
  const projectAgentSettings = { style: 'delegated', model: 'fixture-model-alt', effort: 'high', maxConcurrent: 3 }
  assert.deepEqual(first.agentSettings, projectAgentSettings)
  assert.equal(execFileSync('git', ['-C', first.path, 'rev-parse', 'HEAD'], {
    windowsHide: true, encoding: 'utf8',
  }).trim(), baseCommit)
  await waitOutput(first.id, 'codex> ')
  assert.equal(
    await page.locator('.composer, .user-message, .assistant-message').count(),
    0,
  )
  assert.equal(await page.locator('.task-row').count(), 1)
  assert.equal(await page.locator('.managed-row .row-action').count(), 1)
  const firstGeneration = (await snapshot(first.id)).generation
  await checkTerminalWheel()
  await checkTerminalLinks(first)
  const unique = 'PTY_ONLY_ONCE_TEST'
  await command(unique)
  await waitOutput(first.id, 'OK')
  await waitScreen(unique)
  assert.equal((await terminalText()).split(unique).length - 1, 1)
  // 원시 입력 픽스처 대신 IPC 경계에서 수정 키의 보존과 중복 전송을 확인합니다.
  await app.evaluate(({ ipcMain }) => {
    globalThis.originalTerminalWrite = ipcMain._invokeHandlers.get('terminal:write')
    globalThis.terminalKeyWrites = []
    ipcMain.removeHandler('terminal:write')
    ipcMain.handle('terminal:write', (_event, id, data) => {
      globalThis.terminalKeyWrites.push({ id, data })
    })
  })
  try {
    await page.locator('[aria-label="작업 터미널 입력"]:visible').focus()
    await page.keyboard.press('Shift+Enter')
    await page.keyboard.press('Control+Enter')
    await page.keyboard.press('Control+Shift+Enter')
    await page.keyboard.press('Enter')
    await until(
      () => app.evaluate(() => globalThis.terminalKeyWrites.length === 4),
      '줄바꿈·대기열·일반 Enter 키 전달',
    )
    const keys = await app.evaluate(() => globalThis.terminalKeyWrites)
    const sequences = process.platform === 'win32'
      ? [16, 8, 24].map((modifiers) =>
          `\x1b[13;28;13;1;${modifiers};1_\x1b[13;28;13;0;${modifiers};1_`,
        )
      : [2, 5, 6].map((modifier) => `\x1b[13;${modifier}u`)
    assert.deepEqual(keys, [...sequences, '\r'].map((data) => ({ id: first.id, data })))
    // IME 확정과 Enter가 같은 이벤트 루프에서 발생해도 한글을 먼저 한 번만 전송합니다.
    for (const [modifiers, expected] of [
      [{ shiftKey: true }, sequences[0]],
      [{ ctrlKey: true }, sequences[1]],
      [{}, '\r'],
    ]) {
      await app.evaluate(() => { globalThis.terminalKeyWrites = [] })
      await page.getByLabel('작업 터미널 입력').evaluate(async (input, modifiers) => {
        input.value = ''
        input.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true, data: '' }))
        input.dispatchEvent(new CompositionEvent('compositionupdate', { bubbles: true, data: '한글' }))
        input.value = '한글'
        await new Promise((resolve) => setTimeout(resolve, 0))
        input.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '한글' }))
        input.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'Enter', code: 'Enter', keyCode: 13, which: 13, ...modifiers }))
        input.dispatchEvent(new KeyboardEvent('keyup', { bubbles: true, key: 'Enter', code: 'Enter', keyCode: 13, which: 13, ...modifiers }))
        await new Promise((resolve) => setTimeout(resolve, 20))
      }, modifiers)
      const writes = await app.evaluate(() => globalThis.terminalKeyWrites)
      assert.deepEqual(writes.filter((entry) => entry.data), [
        { id: first.id, data: '한글' }, { id: first.id, data: expected },
      ], '한글 확정 후 Enter 순서 및 마지막 글자 중복 방지')
    }
  } finally {
    await app.evaluate(({ ipcMain }) => {
      ipcMain.removeHandler('terminal:write')
      ipcMain.handle('terminal:write', globalThis.originalTerminalWrite)
      delete globalThis.originalTerminalWrite
      delete globalThis.terminalKeyWrites
    })
  }
  const multilingual = 'UTF8_한글_😀'
  await app.evaluate(({ ipcMain }) => {
    globalThis.originalClipboardPaste = ipcMain._invokeHandlers.get('attachments:clipboard')
    ipcMain.removeHandler('attachments:clipboard')
    ipcMain.handle('attachments:clipboard', () => [])
  })
  await page.evaluate(
    (text) =>
      Object.defineProperty(navigator.clipboard, 'readText', {
        configurable: true,
        value: async () => text,
      }),
    multilingual,
  )
  await page.locator('[aria-label="작업 터미널 입력"]:visible').focus()
  await page.keyboard.press('Control+Shift+v')
  await waitOutput(first.id, multilingual)
  await app.evaluate(({ ipcMain }) => {
    ipcMain.removeHandler('attachments:clipboard')
    ipcMain.handle('attachments:clipboard', globalThis.originalClipboardPaste)
    delete globalThis.originalClipboardPaste
  })
  await page.keyboard.press('Enter')
  await waitScreen(multilingual)
  assert.equal((await terminalText()).split(multilingual).length - 1, 1)
  await command('/help')
  await waitOutput(first.id, 'Commands: /help /model')
  await command('/model')
  await waitOutput(first.id, 'model: fixture-model')
  await command('/slow')
  await waitOutput(first.id, 'working')
  await page.keyboard.press('Control+c')
  await waitOutput(first.id, 'INTERRUPTED')
  assert.equal((await snapshot(first.id)).running, true)
  await page.keyboard.press('Control+f')
  await page.getByLabel('터미널 검색어').fill(unique)
  await page.waitForFunction(() => document.querySelector('.terminal-search-count')?.textContent.includes('1 / 1'))
  await page.getByLabel('터미널 검색어').press('Escape')
  await checkRemoteCursor()
  await checkMiddleInsertion(first)
  // 출력이 진행되는 동안 새로 붙어도 스냅샷과 이벤트를 중복 렌더링하지 않습니다.
  await page.reload()
  await readyTerminal()
  await page.locator('[aria-label="작업 터미널 입력"]:visible').focus()
  await page.keyboard.press('Control+f')
  await page.getByLabel('터미널 검색어').fill(unique)
  await page.waitForFunction(() => document.querySelector('.terminal-search-count')?.textContent.includes('1 / 1'))
  await waitScreen(unique)
  assert.equal((await snapshot(first.id)).generation, firstGeneration)
  assert.equal((await terminalText()).split(unique).length - 1, 1)
  await page.getByLabel('터미널 검색어').press('Escape')
  await page.locator('.task-terminal-slot:not([hidden]) .terminal-host').hover()
  await page.mouse.wheel(0, 100000)
  await page.locator('[aria-label="작업 터미널 입력"]:visible').focus()
  const stateBefore = await tasks()
  await page.keyboard.press('Control+n')
  await creation.waitFor()
  assert.equal(await baseBranch.inputValue(), 'refs/heads/settings-base')
  assert.deepEqual(await tasks(), stateBefore)
  await page.keyboard.press('Escape')
  await creation.waitFor({ state: 'detached' })
  assert.deepEqual(await tasks(), stateBefore)
  await page.getByRole('button', { name: '새 작업', exact: true }).click()
  await creation.waitFor()
  assert.equal(await baseBranch.inputValue(), 'refs/heads/settings-base')
  assert.equal((await tasks()).length, 1)
  await creation.getByRole('button', { name: '취소', exact: true }).click()
  await creation.waitFor({ state: 'detached' })
  await page.keyboard.press('Control+n')
  await creation.waitFor()
  await advanced.click()
  await baseBranch.selectOption('refs/heads/main')
  const workStyle = creation.getByRole('combobox', { name: '작업 스타일', exact: true })
  const subagentEffort = creation.getByRole('combobox', { name: '서브에이전트 추론 수준', exact: true })
  assert.equal(await workStyle.inputValue(), 'delegated')
  assert.equal(await subagentEffort.inputValue(), 'high')
  await workStyle.selectOption('single')
  assert.equal(await subagentEffort.isVisible(), false)
  await workStyle.selectOption('delegated')
  await creation.getByRole('combobox', { name: '서브에이전트 모델', exact: true }).selectOption('fixture-model-alt')
  await subagentEffort.selectOption('low')
  await creation.getByRole('spinbutton', { name: '서브에이전트 최대 동시 실행 수', exact: true }).fill('2')
  await creation.getByRole('textbox', { name: '새 작업 이름', exact: true })
    .fill('단축키 작업')
  await creation.getByRole('button', { name: '만들기', exact: true }).click()
  await creation.waitFor({ state: 'detached' })
  await page.waitForFunction(
    () => document.querySelectorAll('.task-row').length === 2,
  )
  await readyTerminal()
  const second = (await tasks()).find((task) => task.id !== first.id)
  assert.equal(second.name, '단축키 작업')
  assert.deepEqual(second.agentSettings, { style: 'delegated', model: 'fixture-model-alt', effort: 'low', maxConcurrent: 2 })
  assert.equal(execFileSync('git', ['-C', second.path, 'rev-parse', 'HEAD'], {
    windowsHide: true, encoding: 'utf8',
  }).trim(), git('rev-parse', 'main').trim())
  assert.equal(await page.evaluate(async (path) => {
    const key = window.desktop.platform === 'win32' ? path.toLowerCase() : path
    return (await window.desktop.getSettings()).projects[key].baseRef
  }, project), 'refs/heads/settings-base')
  assert.deepEqual(await page.evaluate(async (path) => {
    const key = window.desktop.platform === 'win32' ? path.toLowerCase() : path
    return (await window.desktop.getSettings()).projects[key].agentSettings
  }, project), projectAgentSettings)
  await windowWrite(first.id, 'BACKGROUND_ONCE\r')
  await waitOutput(first.id, 'BACKGROUND_ONCE')
  const workTabs = page.getByRole('tablist', { name: '작업 탭' })
  assert.equal(await workTabs.getByRole('tab').count(), 1)
  assert.equal(await workTabs.getByRole('tab', { name: new RegExp(first.name) }).count(), 0)
  // 다른 Worktree로의 이동은 사이드바에서 수행하며 탭에는 현재 작업만 남습니다.
  await page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).click()
  await readyTerminal()
  await page.locator('.task-terminal-slot:not([hidden]) .terminal-host').hover()
  await page.mouse.wheel(0, 100000)
  await waitScreen('BACKGROUND_ONCE')
  assert.equal((await terminalText()).split('BACKGROUND_ONCE').length - 1, 1)
  assert.equal((await snapshot(first.id)).generation, firstGeneration)
  await checkFileAttachments(first)
  await checkRepositoryFailure(first, second)
  const firstDot = page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).locator('.session-indicator')
  const secondDot = page.locator('.task-row').and(page.getByTitle(second.path, { exact: true })).locator('.session-indicator')
  await until(async () => await firstDot.getAttribute('aria-label') === '연결 안 됨', '세션 관측 전 상태 표시')
  await app.evaluate(({ BrowserWindow }, { workspace, other }) => {
    const web = BrowserWindow.getAllWindows()[0].webContents
    const session = { workspace, title: '관찰 세션', id: 'ui-session', status: 'running', messages: [{ id: 'message', kind: 'assistant', text: '실제 세션 본문 표시' }], requests: [], updatedAt: Date.now(), canAcceptDirectInput: false }
    web.send('codex:session', session)
    web.send('codex:session', { ...session, id: 'ui-child', title: '검증 서브에이전트', parentSessionId: session.id, task: '서브에이전트 작업 설명', messages: [{ id: 'child-message', kind: 'assistant', text: '서브에이전트 실행 결과' }] })
    web.send('codex:session', { ...session, id: 'ui-other', title: '다른 워크트리 세션', workspace: other })
  }, { workspace: first.path, other: second.path })
  await until(async () => await firstDot.getAttribute('aria-label') === '작업 중', '작업 중 상태 표시')
  assert.equal(await firstDot.evaluate((dot) => getComputedStyle(dot).color), 'rgb(108, 177, 123)')
  const terminalIndicator = workTabs.getByRole('tab', { name: first.name, exact: true }).locator('.session-indicator')
  const sessionIndicator = workTabs.getByRole('tab', { name: '세션 · 관찰 세션', exact: true }).locator('.session-indicator')
  const firstDelete = page.getByRole('button', { name: `${first.name} 작업 삭제`, exact: true })
  await workTabs.getByRole('tab', { name: '세션 · 관찰 세션', exact: true }).click()
  for (const [status, label, color] of [
    ['running', '작업 중', 'rgb(108, 177, 123)'],
    ['completed', '작업 완료됨', 'rgb(117, 168, 236)'],
    ['waiting', '질문 대기 중', 'rgb(229, 189, 70)'],
    ['failed', '작업 완료됨', 'rgb(117, 168, 236)'],
    ['interrupted', '작업 완료됨', 'rgb(117, 168, 236)'],
    ['idle', '작업 완료됨', 'rgb(117, 168, 236)'],
    ['running', '작업 중', 'rgb(108, 177, 123)'],
  ]) {
    await app.evaluate(({ BrowserWindow }, { workspace, status }) => {
      BrowserWindow.getAllWindows()[0].webContents.send('codex:session', {
        workspace, title: '관찰 세션', id: 'ui-session', status,
        messages: [{ id: 'message', kind: 'assistant', text: '실제 세션 본문 표시' }],
        requests: [], updatedAt: Date.now(), canAcceptDirectInput: false,
      })
    }, { workspace: first.path, status })
    await until(async () => await page.locator('.session-tab-meta .status-label').innerText() === label, `세션 상세 ${label}`)
    for (const indicator of [firstDot, terminalIndicator, sessionIndicator]) {
      await until(async () => await indicator.getAttribute('aria-label') === label, `작업 목록·터미널·세션 탭 ${label}`)
      assert.equal(await indicator.getAttribute('data-state'), ['idle', 'failed', 'interrupted'].includes(status) ? 'completed' : status)
      if (status === 'failed') assert.ok((await indicator.getAttribute('title')).includes('작업 실패'))
      if (status === 'interrupted') assert.ok((await indicator.getAttribute('title')).includes('작업 중단'))
      if (color) assert.equal(await indicator.evaluate((element) => getComputedStyle(element).color), color)
      const animation = await indicator.locator('svg').evaluate((element) => getComputedStyle(element).animationName)
      assert.equal(animation, 'none')
    }
    if (status === 'running') {
      const working = page.locator('.working-indicator:visible')
      assert.equal(await working.innerText(), 'Codex가 작업하고 있습니다')
      assert.equal(await working.evaluate((element) => element.getAnimations({ subtree: true }).length), 0)
    }
    await firstDelete.waitFor({ state: label === '작업 완료됨' ? 'visible' : 'hidden' })
    assert.equal((await snapshot(first.id)).generation, firstGeneration)
    assert.equal((await snapshot(first.id)).running, true)
    if (status === 'completed') await page.screenshot({ path: 'artifacts/session-status-completed.png' })
  }
  await workTabs.getByRole('tab', { name: first.name, exact: true }).click()
  await page.emulateMedia({ reducedMotion: 'reduce' })
  assert.equal(await terminalIndicator.locator('svg').evaluate((element) => getComputedStyle(element).animationName), 'none')
  assert.equal(await terminalIndicator.getAttribute('data-state'), 'running')
  await page.emulateMedia({ reducedMotion: 'no-preference' })
  console.log('세션 상태 검증 통과: 작업 목록·터미널·세션 탭의 상태와 색상 일치, 실패·중단 상세 보존, 반복 애니메이션 없이 작업 중 표시.')
  // 선택하지 않은 작업도 실시간 상태를 반영합니다.
  for (const [status, label, color] of [
    ['idle', '작업 완료됨', 'rgb(117, 168, 236)'],
    ['waiting', '질문 대기 중', 'rgb(229, 189, 70)'],
    ['completed', '작업 완료됨', 'rgb(117, 168, 236)'],
    ['running', '작업 중', 'rgb(108, 177, 123)'],
  ]) {
    await app.evaluate(({ BrowserWindow }, { workspace, status }) => {
      BrowserWindow.getAllWindows()[0].webContents.send('codex:session', {
        workspace, title: '다른 워크트리 세션', id: 'ui-other', status,
        messages: [], requests: [], updatedAt: Date.now(), canAcceptDirectInput: false,
      })
    }, { workspace: second.path, status })
    await until(async () => await secondDot.getAttribute('aria-label') === label, `백그라운드 작업 ${label}`)
    assert.ok((await secondDot.getAttribute('title')).startsWith(label))
    if (color) assert.equal(await secondDot.evaluate((dot) => getComputedStyle(dot).color), color)
    assert.equal(await firstDot.getAttribute('aria-label'), '작업 중')
  }
  await windowWrite(second.id, '/question\r')
  await waitOutput(second.id, 'QUESTION_WAITING')
  await until(async () => await secondDot.getAttribute('aria-label') === '질문 대기 중', '백그라운드 터미널 질문 대기')
  await windowWrite(second.id, '답변')
  assert.equal(await secondDot.getAttribute('aria-label'), '질문 대기 중')
  await windowWrite(second.id, '\r')
  await until(async () => await secondDot.getAttribute('aria-label') === '작업 중', '답변 제출 후 상태 복원')
  await tabGroup('서브').click()
  await workTabs.getByRole('tab', { name: /검증 서브에이전트/ }).click()
  await page.getByText('서브에이전트 실행 결과', { exact: true }).waitFor()
  assert.equal(await page.getByText('서브에이전트 작업 설명', { exact: true }).count(), 1)
  assert.equal(await workTabs.getByRole('tab', { name: /다른 워크트리 세션/ }).count(), 0)
  assert.equal(await workTabs.getByRole('tab', { name: first.name, exact: true }).count(), 0)
  assert.equal(await page.getByLabel('세션 추가 지시').count(), 0)
  await checkQuestionDraft(first, second)
  // OS 토스트를 띄우지 않고 같은 클릭 이벤트로 작업·세션 선택을 검증합니다.
  await app.evaluate(({ BrowserWindow }, workspace) => {
    BrowserWindow.getAllWindows()[0].webContents.send('notifications:click', { workspace, sessionId: 'ui-session' })
  }, first.path)
  await page.getByText('실제 세션 본문 표시', { exact: true }).waitFor()
  await app.evaluate(({ BrowserWindow }, target) => {
    BrowserWindow.getAllWindows()[0].webContents.send('notifications:click', target)
  }, { workspace: second.path, taskId: second.id })
  await until(() => page.evaluate((id) => JSON.parse(localStorage.getItem('lite-ide.workspace.v3')).taskId === id, second.id), '알림 클릭 작업 전환')
  await readyTerminal()
  await app.evaluate(({ BrowserWindow }, target) => {
    BrowserWindow.getAllWindows()[0].webContents.send('notifications:click', target)
  }, { workspace: first.path, taskId: first.id })
  await until(() => page.evaluate((id) => JSON.parse(localStorage.getItem('lite-ide.workspace.v3')).taskId === id, first.id), '알림 클릭 원래 작업 복원')
  await readyTerminal()
  await app.evaluate(({ BrowserWindow }) => {
    BrowserWindow.getAllWindows()[0].webContents.send('notifications:click', { workspace: '/deleted-workspace', taskId: 'deleted-task' })
  })
  assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('lite-ide.workspace.v3')).taskId), first.id)
  await workTabs.getByRole('tab', { name: /관찰 세션/ }).click()
  await page.getByText('실제 세션 본문 표시', { exact: true }).waitFor()
  await workTabs.getByRole('tab', { name: new RegExp(first.name) }).click()
  assert.equal((await snapshot(first.id)).generation, firstGeneration)
  await command('/child')
  await waitOutput(first.id, 'CHILD_PID:')
  const childPid = Number((await snapshot(first.id)).output.match(/CHILD_PID:(\d+)/)[1])
  await page.getByRole('button', { name: '프로세스', exact: true }).click()
  await page.getByRole('button', { name: `프로세스 ${childPid} 종료`, exact: true }).waitFor()
  const processes = await page.evaluate((path) => window.desktop.inspectProcesses(path), first.path)
  assert.ok(processes.processes.some((process) => process.root && process.taskId === first.id))
  assert.ok(processes.processes.every((process) => process.taskId === first.id))
  await checkCompactProcessLayout(first)
  await page.getByRole('button', { name: `프로세스 ${childPid} 종료`, exact: true }).click()
  await page.getByRole('button', { name: '프로세스 종료 확인', exact: true }).click()
  await waitOutput(first.id, `CHILD_EXIT:${childPid}`)
  assert.equal((await snapshot(first.id)).running, true)
  await page.locator('.process-panel-heading > button').first().click()
  await taskAction(first, '이름 변경')
  const rename = page.getByRole('dialog', {
    name: '작업 이름 변경',
    exact: true,
  })
  await rename
    .getByRole('textbox', { name: '작업 이름', exact: true })
    .fill('통합 작업')
  await rename.getByRole('button', { name: '저장', exact: true }).click()
  await page.getByRole('tab', { name: '통합 작업', exact: true }).waitFor()
  assert.equal(await page.locator('.startup-panel, .agent-heading, .terminal-toolbar').count(), 0)
  assert.equal(
    (await tasks()).find((task) => task.id === first.id).name,
    '통합 작업',
  )
  assert.equal(await page.getByRole('tab', { name: /통합 작업/ }).count(), 1)
  await page.screenshot({ path: 'artifacts/workspace-terminal.png' })
  // 일반 셸은 동일한 작업 폴더에서 실제 명령을 실행합니다.
  await taskAction(first, '셸 터미널')
  await until(
    async () => (await snapshot(first.id))?.kind === 'shell',
    '셸 전환',
  )
  await readyTerminal()
  if (process.platform === 'win32') await waitOutput(first.id, 'PS ')
  else await until(async () => !!(await snapshot(first.id))?.output, '셸 시작')
  const shellGeneration = (await snapshot(first.id)).generation
  assert.equal(await page.getByRole('button', { name: '파일 첨부', exact: true }).count(), 0)
  await assert.rejects(page.evaluate(({ id, generation }) => window.desktop.stageAttachments({
    taskId: id, generation, files: [],
  }), { id: first.id, generation: shellGeneration }), /Codex 터미널/)
  assert.notEqual(shellGeneration, firstGeneration)
  await until(async () => await firstDot.getAttribute('aria-label') === '연결 안 됨', '셸 전환 시 에이전트 연결 해제 표시')
  assert.equal(await firstDot.getAttribute('data-state'), 'disconnected')
  await until(async () => await workTabs.getByRole('tab', { name: '통합 작업', exact: true })
    .locator('.session-indicator').getAttribute('aria-label') === '연결 안 됨', '셸 생존 상태와 Codex 작업 상태 구분')
  await command(
    process.platform === 'win32'
      ? "Write-Output 'REAL_SHELL_OK'"
      : "printf 'REAL_SHELL_OK\n'",
  )
  await waitScreen('REAL_SHELL_OK')
  await page.waitForFunction(() =>
    document
      .querySelector('.task-terminal-slot:not([hidden]) .xterm-accessibility-tree')
      ?.innerText.split('\n')
      .some((line) => line.trim() === 'REAL_SHELL_OK'),
  )
  await command('git branch --show-current')
  await waitScreen(first.branch)
  await writeFile(join(first.path, 'dirty.txt'), '보호할 파일\n', 'utf8')
  await page.getByRole('button', { name: '변경 사항 새로고침' }).click()
  await page.getByRole('treeitem', { name: 'dirty.txt', exact: true }).waitFor()
  await page.getByRole('treeitem', { name: 'dirty.txt', exact: true }).click()
  await page.getByText('+보호할 파일', { exact: false }).waitFor()
  assert.equal(await page.locator('.changes-panel .diff-preview').count(), 0)
  assert.equal(await page.locator('.agent-panel .main-diff').count(), 1)
  await page.getByRole('treeitem', { name: 'dirty.txt', exact: true }).click()
  assert.equal(await page.getByRole('tab', { name: 'dirty.txt', exact: true }).count(), 1)
  // 변경 내용 탭을 보고 있어도 응답 대기 알림은 터미널·세션을 앞으로 전환합니다.
  await app.evaluate(({ BrowserWindow }, target) => {
    BrowserWindow.getAllWindows()[0].webContents.send('notifications:click', target)
  }, { workspace: first.path, taskId: first.id })
  await page.locator('.agent-panel .main-diff').waitFor({ state: 'hidden' })
  await readyTerminal()
  await tabGroup('파일').click()
  await page.getByText('+보호할 파일', { exact: false }).waitFor()
  await app.evaluate(({ BrowserWindow }, target) => {
    BrowserWindow.getAllWindows()[0].webContents.send('notifications:click', target)
  }, { workspace: first.path, sessionId: 'ui-session' })
  await page.locator('.agent-panel .main-diff').waitFor({ state: 'hidden' })
  await page.getByText('실제 세션 본문 표시', { exact: true }).waitFor()
  await tabGroup('파일').click()
  await page.getByText('+보호할 파일', { exact: false }).waitFor()
  await mkdir(join(first.path, 'src', 'nested'), { recursive: true })
  await writeFile(join(first.path, 'src', 'nested', '한글.ts'), '중첩 변경 파일\n', 'utf8')
  await page.getByRole('button', { name: '변경 사항 새로고침' }).click()
  const folder = page.getByRole('treeitem', { name: 'src', exact: true })
  const nested = page.getByRole('treeitem', { name: 'src/nested/한글.ts', exact: true })
  await nested.waitFor()
  const fileMenu = page.getByRole('menu', { name: '변경 파일 동작', exact: true })
  const revealFile = fileMenu.getByRole('menuitem', { name: revealMenuLabel, exact: true })
  await withFileActionSpy(async (fileActions) => {
    const filePath = join(first.path, 'src', 'nested', '한글.ts')
    await nested.click({ button: 'right' })
    await revealFile.click()
    await until(async () => (await fileActions()).length === 1, '변경 파일 위치 열기')
    await nested.focus()
    await nested.press('Shift+F10')
    await fileMenu.getByRole('menuitem', { name: '파일 열기', exact: true }).click()
    await until(async () => (await fileActions()).length === 2, '변경 파일 열기')
    assert.deepEqual(await fileActions(), [['reveal', filePath], ['open', filePath]])
    assert.equal(await page.getByRole('tab', { name: 'dirty.txt', exact: true }).getAttribute('aria-selected'), 'true')

    const fileAction = (path, action) => page.evaluate(({ workspace, path, action }) =>
      window.desktop.performFileAction(workspace, path, action), { workspace: first.path, path, action })
    await assert.rejects(fileAction('src/nested/removed.ts', 'open'), /파일이 삭제되었거나 이동/)
    await assert.rejects(fileAction('../outside.txt', 'reveal'), /프로젝트 내부/)
    await assert.rejects(fileAction('.git', 'open'), /프로젝트 내부/)
    await fileAction('src/nested/removed/subdir/file.ts', 'reveal')
    assert.deepEqual((await fileActions()).at(-1), ['open', join(first.path, 'src', 'nested')])
  })
  await folder.click()
  assert.equal(await folder.getAttribute('aria-expanded'), 'false')
  assert.equal(await nested.count(), 0)
  await page.getByRole('textbox', { name: '변경 파일 검색', exact: true }).fill('한글.ts')
  await nested.waitFor()
  await nested.click()
  await page.getByText('+중첩 변경 파일', { exact: false }).waitFor()
  await page.getByRole('textbox', { name: '변경 파일 검색', exact: true }).fill('없는 파일')
  await page.getByText('검색 결과가 없습니다.', { exact: true }).waitFor()
  await page.getByRole('textbox', { name: '변경 파일 검색', exact: true }).fill('')
  assert.equal(await folder.getAttribute('aria-expanded'), 'false')
  await folder.click()
  assert.equal(await nested.getAttribute('aria-selected'), 'true')
  await checkBackgroundRefresh(first)
  await checkRepositoryTree(first, second)
  await page.screenshot({ path: 'artifacts/changes-diff.png' })
  await writeFile(join(second.path, 'dirty.txt'), '다른 Worktree 파일\n', 'utf8')
  await page.locator('.task-row').and(page.getByTitle(second.path, { exact: true })).click()
  await page.getByRole('button', { name: '변경 사항 새로고침' }).click()
  await page.getByRole('treeitem', { name: 'dirty.txt', exact: true }).click()
  await page.getByText('+다른 Worktree 파일', { exact: false }).waitFor()
  assert.equal(await page.getByRole('tab', { name: 'dirty.txt', exact: true }).count(), 1)
  await page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).click()
  await tabGroup('파일').click()
  assert.equal(await page.getByRole('tab', { name: '한글.ts', exact: true }).getAttribute('aria-selected'), 'true')
  await page.getByRole('tab', { name: 'dirty.txt', exact: true }).click()
  await page.getByText('+보호할 파일', { exact: false }).waitFor()
  await page.getByRole('button', { name: '변경 내용 닫기', exact: true }).click()
  await readyTerminal()
  assert.equal((await snapshot(first.id)).generation, shellGeneration)
  await tabGroup('파일').click()
  await page.getByLabel('한글.ts 탭 닫기', { exact: true }).click()
  await page.locator('.task-row').and(page.getByTitle(second.path, { exact: true })).click()
  await tabGroup('파일').click()
  await page.getByLabel('dirty.txt 탭 닫기', { exact: true }).click()
  await page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).click()
  await rm(join(second.path, 'dirty.txt'))
  await taskAction({ ...first, name: '통합 작업' }, '작업 삭제')
  const deleting = page.getByRole('dialog', { name: '작업 삭제', exact: true })
  await deleting
    .getByRole('button', { name: '변경 사항 포함 삭제', exact: true })
    .waitFor()
  assert.equal((await snapshot(first.id)).running, true)
  await deleting.getByRole('button', { name: '취소', exact: true }).click()
  await rm(join(first.path, 'dirty.txt'))
  await writeFile(
    join(second.path, '확인 후 삭제.txt'),
    '버릴 변경 사항\n',
    'utf8',
  )
  // 저장된 브랜치가 달라져도 삭제 직전에 실제 연결된 브랜치를 사용합니다.
  const switchedBranch = 'feature/switched-for-delete'
  execFileSync('git', ['-C', second.path, 'switch', '-c', switchedBranch], {
    windowsHide: true, encoding: 'utf8',
  })
  await assert.rejects(
    page.evaluate(
      (task) => window.desktop.deleteWorktree(task.project, task.path),
      second,
    ),
    /확인/,
  )
  assert.equal((await snapshot(second.id)).running, true)
  await app.evaluate(({ BrowserWindow }, workspace) => {
    BrowserWindow.getAllWindows()[0].webContents.send('codex:session', {
      workspace, title: '다른 워크트리 세션', id: 'ui-other', status: 'completed',
      messages: [], requests: [], updatedAt: Date.now(), canAcceptDirectInput: false,
    })
  }, second.path)
  const secondDelete = page.getByRole('button', { name: `${second.name} 작업 삭제`, exact: true })
  await secondDelete.focus()
  await page.keyboard.press('Enter')
  await deleting.getByText(`현재 연결된 로컬 브랜치: ${switchedBranch}`, { exact: true }).waitFor()
  assert.equal(
    await page.getByRole('dialog', { name: '작업 삭제', exact: true }).count(),
    1,
  )
  await deleting.getByRole('button', { name: '취소', exact: true }).click()
  assert.equal((await tasks()).length, 2)
  assert.equal((await snapshot(second.id)).running, true)
  assert.equal(await readFile(join(second.path, '확인 후 삭제.txt'), 'utf8'), '버릴 변경 사항\n')
  const firstRow = page.locator('.task-row').and(page.getByTitle(first.path, { exact: true }))
  const secondRow = page.locator('.task-row').and(page.getByTitle(second.path, { exact: true }))
  await app.evaluate(({ ipcMain }) => {
    globalThis.originalWorktreeDelete = ipcMain._invokeHandlers.get('worktree:delete')
    ipcMain.removeHandler('worktree:delete')
    ipcMain.handle('worktree:delete', async (...args) => {
      const shouldDelete = await new Promise((resolve) => { globalThis.finishWorktreeDeletion = resolve })
      delete globalThis.finishWorktreeDeletion
      if (!shouldDelete) throw new Error('BACKGROUND_DELETE_FAILURE')
      return globalThis.originalWorktreeDelete(...args)
    })
  })
  try {
    const confirmDeletion = async () => {
      await secondDelete.click()
      await deleting.getByRole('button', { name: '변경 사항 포함 삭제', exact: true }).click()
      await deleting.waitFor({ state: 'hidden' })
      await secondRow.waitFor({ state: 'detached' })
      await until(() => app.evaluate(() => !!globalThis.finishWorktreeDeletion), '백그라운드 삭제 요청')
      assert.equal((await tasks()).length, 2)
    }
    await secondRow.click()
    await confirmDeletion()
    await firstRow.click()
    await readyTerminal()
    await app.evaluate(() => globalThis.finishWorktreeDeletion(false))
    await secondRow.waitFor()
    await page.getByRole('alert').filter({ hasText: `${second.name} 작업을 삭제하지 못했습니다.` }).waitFor()
    assert.equal(await firstRow.getAttribute('aria-current'), 'page')
    assert.equal((await tasks()).length, 2)
    assert.equal(await readFile(join(second.path, '확인 후 삭제.txt'), 'utf8'), '버릴 변경 사항\n')
    await page.getByRole('button', { name: '오류 닫기', exact: true }).click()

    await confirmDeletion()
    await taskAction({ ...first, name: '통합 작업' }, '이름 변경')
    const renaming = page.getByRole('dialog', { name: '작업 이름 변경', exact: true })
    await renaming.getByRole('textbox', { name: '작업 이름', exact: true }).waitFor()
    await app.evaluate(() => globalThis.finishWorktreeDeletion(true))
    await until(async () => (await tasks()).length === 1, '백그라운드 삭제 완료')
    assert.equal(await renaming.isVisible(), true)
    await renaming.getByRole('button', { name: '취소', exact: true }).click()
    assert.equal(await secondRow.count(), 0)
  } finally {
    await app.evaluate(({ ipcMain }) => {
      globalThis.finishWorktreeDeletion?.(false)
      ipcMain.removeHandler('worktree:delete')
      ipcMain.handle('worktree:delete', globalThis.originalWorktreeDelete)
      delete globalThis.originalWorktreeDelete
    })
  }
  assert.equal(await firstRow.getAttribute('aria-current'), 'page')
  assert.equal((await tasks()).length, 1)
  assert.equal(await stat(second.path).catch(() => null), null)
  assert.equal(git('branch', '--list', switchedBranch).trim(), '')
  assert.ok(git('branch', '--list', second.branch).trim())
  assert.equal(await snapshot(second.id), null)
  await app.evaluate(({ BrowserWindow }) =>
    BrowserWindow.getAllWindows()[0].setSize(960, 640),
  )
  await dragPanel('프로젝트 패널 크기 조절', 1000)
  const minWidths = await panelWidths()
  assert.ok(minWidths[0] >= 189 && minWidths[1] >= 359 && minWidths[2] >= 239)
  assert.equal(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
    true,
  )
  await page.getByRole('button', { name: '변경 패널 전환' }).click()
  assert.equal(await page.locator('.panel').count(), 2)
  await page.getByRole('button', { name: '변경 패널 전환' }).click()
  await checkTitlebar(page, app)
  await page.getByRole('button', { name: '라이트 테마' }).click()
  await page.screenshot({ path: 'artifacts/workspace-terminal-compact.png' })
  await page.keyboard.press('Control+,')
  const settings = page.getByRole('dialog', { name: '설정', exact: true })
  await settings.getByRole('tab', { name: '일반', exact: true }).click()
  await checkBrowserSettings(settings)
  await checkSettingsUpdate(settings)
  const notificationToggle = settings.getByRole('checkbox', { name: '데스크톱 알림 사용', exact: true })
  await notificationToggle.uncheck()
  await settings.getByRole('combobox', { name: '알림음', exact: true }).selectOption('glass')
  await settings.getByRole('slider', { name: '알림음 볼륨', exact: true }).evaluate((input) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, '35')
    input.dispatchEvent(new Event('input', { bubbles: true }))
  })
  await settings.getByRole('button', { name: '미리듣기', exact: true }).click()
  await settings.getByRole('status').filter({ hasText: '선택한 알림음을' }).waitFor()
  const beforeCancel = await page.evaluate(() => window.desktop.getSettings())
  await settings.getByRole('button', { name: '음원 파일 선택', exact: true }).click()
  assert.deepEqual(await page.evaluate(() => window.desktop.getSettings()), beforeCancel)
  await settings.getByRole('button', { name: '알림 설정 저장', exact: true }).click()
  await settings.getByRole('status').filter({ hasText: '알림 설정을 저장' }).waitFor()
  await settings.getByRole('checkbox', { name: '데스크톱 알림 사용', exact: true }).scrollIntoViewIfNeeded()
  await page.screenshot({ path: 'artifacts/notification-settings.png' })
  const notificationSettings = await page.evaluate(() => window.desktop.getSettings())
  assert.deepEqual(notificationSettings.notifications, { enabled: false, soundEnabled: true, sound: 'glass', volume: 35 })
  assert.equal(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().length), 1)
  await settings
    .getByRole('tab', { name: '프로그램 정보', exact: true })
    .click()
  const info = await page.evaluate(() => window.desktop.getAppInfo())
  assert.equal(
    info.version,
    JSON.parse(await readFile('package.json', 'utf8')).version,
  )
  await settings.getByRole('button', { name: '닫기', exact: true }).click()
  await checkSettingsLayout()
  await taskAction(first, 'Codex 터미널')
  await waitOutput(first.id, 'fixture · resume')
  assert.deepEqual((await page.evaluate(() => window.desktop.getSettings())).notifications,
    { enabled: false, soundEnabled: true, sound: 'glass', volume: 35 })
  await command('/question')
  await waitOutput(first.id, 'QUESTION_WAITING')
  assert.equal(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().length), 1)
  await app.close()
  app = await launch()
  page = await app.firstWindow()
  observeErrors(page)
  page.setDefaultTimeout(15000)
  await readyTerminal()
  await page.getByRole('tab', { name: '통합 작업', exact: true }).waitFor()
  await waitOutput(first.id, 'fixture · resume')
  assert.equal((await tasks()).length, 1)
  assert.deepEqual((await page.evaluate(() => window.desktop.getSettings())).notifications,
    { enabled: false, soundEnabled: true, sound: 'glass', volume: 35 })
  assert.equal((await tasks())[0].path, first.path)
  // Git에서 이미 제거된 작업을 재시작 후에도 보존하고, 파일을 건드리지 않고 정리합니다.
  await createDraftTask()
  const stale = (await tasks()).find((task) => task.id !== first.id)
  await page.evaluate((id) => window.desktop.closeTerminal(id), stale.id)
  git('worktree', 'remove', '--force', '--', stale.path)
  await mkdir(stale.path)
  await writeFile(join(stale.path, '보존.txt'), '남아 있는 파일', 'utf8')
  await app.close()
  app = await launch()
  page = await app.firstWindow()
  observeErrors(page)
  page.setDefaultTimeout(15000)
  await page.getByText(/작업 경로를 사용할 수 없습니다/).first().waitFor()
  const unavailableChanges = page.getByRole('complementary', { name: '변경 사항', exact: true })
  await unavailableChanges.getByText('Git 저장소가 아닙니다', { exact: true }).waitFor()
  assert.equal(await unavailableChanges.getByRole('alert').count(), 0)
  assert.equal((await tasks()).length, 2)
  await page.getByRole('button', { name: `${stale.name} 작업 삭제`, exact: true }).click()
  const cleanup = page.getByRole('dialog', { name: '작업 삭제', exact: true })
  await cleanup.getByRole('button', { name: '로컬 기록 정리', exact: true }).click()
  await cleanup.waitFor({ state: 'hidden' })
  await until(async () => (await tasks()).length === 1, '백그라운드 로컬 기록 정리 완료')
  assert.equal(await readFile(join(stale.path, '보존.txt'), 'utf8'), '남아 있는 파일')
  assert.ok(git('branch', '--list', stale.branch).trim())
  await checkStartupFlow()
  await checkPeriodicTabs()
  assert.deepEqual(errors, [])
  assert.equal(
    await app.evaluate(({ BrowserWindow }) =>
      BrowserWindow.getAllWindows()[0].isVisible(),
    ),
    false,
  )
  console.log(
    'UI 검증 통과: 프로젝트/탭 +·단축키 생성 창·취소 시 작업/Worktree 보존, 기준 브랜치 기본값 저장·작업별 변경·실제 생성 커밋 확인, 실제 PTY 셸 명령, Codex 터미널 명령·Ctrl+C, 입력/재연결 출력 중복 방지, 탭 전환과 백그라운드 출력, 작업·Worktree 단일 이름/삭제, 변경 사항 1회 확인 삭제·취소 시 보존·프로세스 종료·브랜치 삭제, 재시작 복원, 패널 조절·960px·라이트 테마·타이틀바·설정·diff. 창을 숨김 상태로 유지했습니다.',
  )
  }
} catch (error) {
  if (page && !page.isClosed()) {
    await page.screenshot({ path: 'artifacts/workspace-terminal-failure.png' })
    console.error(await page.locator('body').innerText())
    console.error(
      'PTY FAILURE',
      await page.evaluate(async () => {
        const list = JSON.parse(
          localStorage.getItem('lite-ide.workspace.v3'),
        ).tasks
        return Promise.all(
          list.map((task) => window.desktop.terminalSnapshot(task.id)),
        )
      }),
    )
  }
  throw error
} finally {
  await app.close()
}
async function windowWrite(id, data) {
  await page.evaluate(
    ({ id, data }) => window.desktop.writeTerminal(id, data),
    { id, data },
  )
}

async function checkStartupFlow() {
  const win = process.platform === 'win32'
  const successfulScript = win
    ? "Write-Output 'STARTUP_BEGIN'; Start-Sleep -Seconds 2; Set-Content -Encoding utf8 startup-ready.txt '설치 완료'; Write-Output 'STARTUP_DONE'"
    : "printf 'STARTUP_BEGIN\\n'; sleep 2; printf '설치 완료' > startup-ready.txt; printf 'STARTUP_DONE\\n'"
  const scriptPath = `scripts/startup.${win ? 'ps1' : 'sh'}`
  const setScript = async (script, auto = true, workspace = project) => {
    await mkdir(join(workspace, 'scripts'), { recursive: true })
    await writeFile(join(workspace, scriptPath), (win ? '\ufeff' : '') + script, 'utf8')
    if (workspace === project) {
      git('add', scriptPath)
      git('-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'Startup fixture')
    }
    await page.evaluate(async ({ project, scriptPath, auto }) => {
      const key = window.desktop.platform === 'win32' ? project.toLowerCase() : project
      const previous = (await window.desktop.getSettings()).projects[key]
      await window.desktop.updateProjectSettings(project, { ...previous, baseRef: 'refs/heads/main', startupScriptPath: scriptPath, startupAutoRun: auto })
    }, { project, scriptPath, auto })
  }
  const startup = (task) => page.evaluate((path) => window.desktop.startupSnapshot(path), task.path)
  const create = async (name) => {
    await openTaskCreation()
    const dialog = page.getByRole('dialog', { name: '새 작업', exact: true })
    await dialog.getByText('고급 설정', { exact: true }).click()
    await dialog.getByRole('textbox', { name: '새 작업 이름', exact: true }).fill(name)
    await dialog.getByRole('textbox', { name: '목적', exact: true }).fill('초기화 후 요청 전달')
    const requirements = dialog.getByRole('textbox', { name: '요구사항', exact: true })
    await requirements.fill(`FIRST_PROMPT_${name}`)
    if (name === 'Startup 성공' || name === 'Startup 실패') {
      const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=='
      const area = dialog.locator('.attachment-area')
      await dialog.locator('input[type="file"]').setInputFiles({ name: '첫 요청 설명.md', mimeType: 'text/markdown', buffer: Buffer.from('초기 첨부 내용') })
      await area.getByText('첫 요청 설명.md', { exact: true }).waitFor()
      await dialog.getByText('고급 설정', { exact: true }).click()
      const nativeImageOnly = name === 'Startup 성공'
      if (nativeImageOnly) await app.evaluate(({ clipboard, nativeImage }, png) => {
        globalThis.originalImageReader = clipboard.readImage
        clipboard.readImage = () => nativeImage.createFromBuffer(Buffer.from(png, 'base64'))
      }, png)
      try {
        await requirements.fill(`FIRST_PROMPT_${name}[파일#1]선택한 문장`)
        await requirements.evaluate((textarea, { png, nativeImageOnly }) => {
          const data = new DataTransfer()
          if (!nativeImageOnly) data.items.add(new File([Uint8Array.from(atob(png), (char) => char.charCodeAt(0))], '첫 이미지.png', { type: 'image/png' }))
          textarea.setSelectionRange(textarea.value.indexOf('선택한 문장'), textarea.value.length)
          textarea.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data }))
        }, { png, nativeImageOnly })
        await until(async () => (await requirements.inputValue()) === `FIRST_PROMPT_${name}[파일#1][파일#2]` && await area.getAttribute('aria-busy') === 'false', '선택한 문장을 이미지 첨부 번호로 교체')
        await area.getByText(nativeImageOnly ? '붙여넣은 이미지.png' : '첫 이미지.png', { exact: true }).waitFor()
      } finally {
        if (nativeImageOnly) await app.evaluate(({ clipboard }) => { clipboard.readImage = globalThis.originalImageReader; delete globalThis.originalImageReader })
      }
      assert.equal(await dialog.locator('.initial-request-preview, .attachment-card, .attachment-preview').count(), 0)
      assert.equal(await dialog.getByRole('button', { name: '입력에 추가', exact: true }).count(), 0)
      await page.screenshot({ path: 'artifacts/initial-attachments.png' })
    }
    await dialog.getByRole('button', { name: '만들고 시작', exact: true }).click()
    await dialog.waitFor({ state: 'detached' })
    await until(async () => (await tasks()).some((task) => task.name === name), '초기화 작업 생성')
    return (await tasks()).find((task) => task.name === name)
  }
  const assertBlocked = async (task) => {
    assert.equal(await snapshot(task.id), null)
    await assert.rejects(page.evaluate((task) => window.desktop.openTerminal({ taskId: task.id, workspace: task.path, kind: 'codex', cols: 80, rows: 24 }), task), /Startup/)
    await assert.rejects(page.evaluate((task) => window.desktop.sendMessage({ sessionId: task.id, workspace: task.path, text: 'blocked' }), task), /Startup/)
  }
  // 레포에 커밋된 파일 경로와 자동 실행 선택을 실제 설정 폼에서 확인합니다.
  await setScript(successfulScript)
  await page.getByRole('button', { name: '설정', exact: true }).click()
  const settings = page.getByRole('dialog', { name: '설정', exact: true })
  await settings.getByRole('tab', { name: '프로젝트', exact: true }).click()
  await settings.getByRole('textbox', { name: 'Startup 스크립트 파일 경로', exact: true }).fill(scriptPath)
  await settings.getByRole('checkbox', { name: '새 Worktree Startup 자동 실행', exact: true }).check()
  await settings.getByRole('button', { name: '저장', exact: true }).click()
  await settings.getByText('프로젝트 기본값을 저장했습니다. 다음 새 작업부터 적용됩니다.', { exact: true }).waitFor()
  await settings.getByRole('button', { name: '닫기', exact: true }).click()
  const successful = await create('Startup 성공')
  assert.equal(successful.initialPrompt, '## 목적\n초기화 후 요청 전달\n\n## 요구사항\nFIRST_PROMPT_Startup 성공[파일#1][파일#2]')
  assert.equal((await startup(successful)).status, 'running')
  await assertBlocked(successful)
  const original = (await tasks()).find((task) => task.name === '통합 작업')
  await page.locator('.task-row').and(page.getByTitle(original.path, { exact: true })).click()
  await until(async () => (await startup(successful))?.status === 'completed', 'Startup 성공')
  await waitOutput(successful.id, 'FIRST_PROMPT_Startup 성공')
  await waitOutput(successful.id, 'FILE_ATTACHMENTS_READ:1')
  await waitOutput(successful.id, 'IMAGE_FILES_READ:1')
  await page.locator('.task-row').and(page.getByTitle(successful.path, { exact: true })).click()
  await readyTerminal()
  await waitScreen('FIRST_PROMPT_Startup 성공')
  assert.equal(await page.locator('.startup-panel, .agent-heading, .terminal-toolbar').count(), 0)
  await page.screenshot({ path: 'artifacts/terminal-clean.png' })
  assert.ok((await readFile(join(successful.path, 'startup-ready.txt'), 'utf8')).includes('설치 완료'))
  // 실패한 초기화는 에이전트 호출 없이 로그와 재시도 경로를 제공합니다.
  await setScript(win ? "Write-Output 'STARTUP_FAILED'; exit 7" : "printf 'STARTUP_FAILED\\n'; exit 7")
  const failed = await create('Startup 실패')
  await until(async () => (await startup(failed))?.status === 'failed', 'Startup 실패')
  await assertBlocked(failed)
  await page.getByText('프로젝트의 Startup 스크립트가 완료되지 않아 에이전트를 시작하지 않았습니다.', { exact: true }).waitFor()
  await page.getByText(`프로젝트 스크립트 · ${scriptPath}`, { exact: true }).waitFor()
  await page.getByLabel('Startup 로그', { exact: true }).filter({ hasText: 'STARTUP_FAILED' }).waitFor()
  await page.screenshot({ path: 'artifacts/startup-failed.png' })
  await app.close()
  app = await launch()
  page = await app.firstWindow()
  observeErrors(page)
  page.setDefaultTimeout(15000)
  await page.getByRole('tab', { name: 'Startup 실패', exact: true }).waitFor()
  await page.getByText('프로젝트의 Startup 스크립트가 완료되지 않아 에이전트를 시작하지 않았습니다.', { exact: true }).waitFor()
  assert.equal((await startup(failed)).status, 'stopped')
  await assertBlocked(failed)
  await setScript(win ? "Write-Output 'LATEST_SCRIPT_RECOVERED'" : "printf 'LATEST_SCRIPT_RECOVERED\\n'", true, failed.path)
  await page.getByRole('button', { name: 'Startup 실행', exact: true }).click()
  await readyTerminal()
  await waitOutput(failed.id, 'FIRST_PROMPT_Startup 실패')
  await waitOutput(failed.id, 'FILE_ATTACHMENTS_READ:1')
  await waitOutput(failed.id, 'IMAGE_FILES_READ:1')
  assert.equal(await page.locator('.startup-panel').count(), 0)
  assert.match((await startup(failed)).output, /LATEST_SCRIPT_RECOVERED/)
  // 자동 실행을 꺼 둔 프로젝트는 기존처럼 바로 에이전트를 시작합니다.
  await setScript(win ? 'Start-Sleep -Seconds 60' : 'sleep 60', false)
  const disabled = await create('Startup 자동 끔')
  await readyTerminal()
  assert.equal(await startup(disabled), null)
  await waitOutput(disabled.id, 'FIRST_PROMPT_Startup 자동 끔')
  await setScript(win ? "Write-Output 'LONG_STARTUP'; Start-Sleep -Seconds 60" : "printf 'LONG_STARTUP\\n'; sleep 60")
  const stopped = await create('Startup 중지')
  const startupLabel = 'Startup 스크립트 실행 중'
  const stoppedTab = page.getByRole('tab', { name: stopped.name, exact: true })
  const stoppedRow = page.locator('.task-row').and(page.getByTitle(stopped.path, { exact: true }))
  const startupIcon = { name: startupLabel, exact: true }
  const tabIndicator = stoppedTab.getByRole('img', startupIcon)
  const rowIndicator = stoppedRow.getByRole('img', startupIcon)
  const skipStartup = page.getByRole('button', { name: '초기화 건너뛰고 시작', exact: true })
  await tabIndicator.locator('svg.lucide-wrench').waitFor()
  await rowIndicator.waitFor()
  assert.equal(await skipStartup.count(), 0)
  assert.equal(await stoppedTab.getAttribute('aria-description'), startupLabel)
  assert.ok((await stoppedTab.getAttribute('title')).includes(startupLabel))
  const startupTabWidth = (await stoppedTab.boundingBox())?.width
  await page.locator('.task-row').and(page.getByTitle(disabled.path, { exact: true })).click()
  const otherTab = page.getByRole('tab', { name: disabled.name, exact: true })
  await otherTab.waitFor()
  assert.equal(await otherTab.getByRole('img', startupIcon).count(), 0)
  assert.equal(await rowIndicator.isVisible(), true)
  await stoppedRow.click()
  await page.getByRole('button', { name: 'Startup 중지', exact: true }).click()
  await until(async () => (await startup(stopped))?.status === 'stopped', 'Startup 중지')
  await tabIndicator.waitFor({ state: 'detached' })
  await rowIndicator.waitFor({ state: 'detached' })
  assert.equal((await stoppedTab.boundingBox())?.width, startupTabWidth)
  await assertBlocked(stopped)
  await page.screenshot({ path: 'artifacts/startup-stopped.png' })
  await skipStartup.click()
  await readyTerminal()
  await waitOutput(stopped.id, 'FIRST_PROMPT_Startup 중지')
  assert.equal((await startup(stopped)).status, 'skipped')
  // Superset 경로 변수는 자동 실행과 IPC를 통한 수동 재실행 모두에서 전달합니다.
  const supersetPath = './.superset/setup.sh'
  await mkdir(join(project, '.superset'), { recursive: true })
  await writeFile(join(project, 'superset-source.txt'), 'Superset 원본 파일', 'utf8')
  await writeFile(join(project, supersetPath), [
    '#!/usr/bin/env sh', 'set -eu',
    'cp "$SUPERSET_ROOT_PATH/superset-source.txt" "$SUPERSET_WORKSPACE_PATH/superset-ready.txt"',
    'echo SUPERSET_DONE', '',
  ].join(win ? '\r\n' : '\n'), 'utf8')
  git('add', '.superset/setup.sh')
  git('-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'Superset fixture')
  await page.evaluate(async ({ project, supersetPath }) => {
    const key = window.desktop.platform === 'win32' ? project.toLowerCase() : project
    const previous = (await window.desktop.getSettings()).projects[key]
    await window.desktop.updateProjectSettings(project, { ...previous, startupScriptPath: supersetPath })
  }, { project, supersetPath })
  const superset = await create('Superset 초기화')
  await until(async () => (await startup(superset))?.status === 'completed', 'Superset .sh 자동 실행')
  await waitOutput(superset.id, 'FIRST_PROMPT_Superset 초기화')
  assert.equal(await readFile(join(superset.path, 'superset-ready.txt'), 'utf8'), 'Superset 원본 파일')
  await writeFile(join(project, 'superset-source.txt'), '수동 재실행 원본 파일', 'utf8')
  await page.evaluate(({ project, path }) => window.desktop.runStartup(project, path), { project, path: superset.path })
  await until(async () => (await startup(superset))?.status === 'completed', 'Superset .sh 수동 실행')
  assert.equal(await readFile(join(superset.path, 'superset-ready.txt'), 'utf8'), '수동 재실행 원본 파일')
  console.log('Startup UI 검증 통과: 초기화 성공 후 Codex 시작, 실패한 스크립트 경로와 로그 표시, 실패·중지 시 Codex 차단, 앱 복원 후 재시도, 작업별 초기화 건너뛰기, 자동 실행 설정, Superset 스크립트 호환.')
}

async function checkBackgroundRefresh(task) {
  const generation = (await snapshot(task.id)).generation
  await app.evaluate(({ ipcMain }) => {
    globalThis.refreshHandlers = new Map()
    globalThis.refreshRequests = 0
    globalThis.refreshResizeCalls = 0
    for (const channel of ['repository:inspect', 'repository:diff', 'terminal:resize']) {
      const original = ipcMain._invokeHandlers.get(channel)
      globalThis.refreshHandlers.set(channel, original)
      ipcMain.removeHandler(channel)
      ipcMain.handle(channel, async (event, ...args) => {
        if (channel === 'terminal:resize') globalThis.refreshResizeCalls++
        else {
          globalThis.refreshRequests++
          await new Promise((resolve) => setTimeout(resolve, 600))
        }
        return original(event, ...args)
      })
    }
  })
  try {
    await page.evaluate(() => {
      const nodes = [document.querySelector('.repository-changes-view:not([hidden]) .changes-content:not([hidden]) .file-tree'), document.querySelector('.main-diff pre'), document.querySelector('[role="tab"][aria-selected="true"]')]
      globalThis.flickerState = { nodes, removals: 0, text: nodes[1].innerText }
      globalThis.flickerObserver = new MutationObserver((records) => {
        for (const record of records) for (const removed of record.removedNodes)
          if (nodes.some((node) => removed === node || removed.contains(node))) globalThis.flickerState.removals++
      })
      globalThis.flickerObserver.observe(document.querySelector('.workspace-layout'), { childList: true, subtree: true })
    })
    await page.getByRole('button', { name: '변경 사항 새로고침' }).click()
    await until(() => app.evaluate(() => globalThis.refreshRequests >= 2), '배경 갱신 요청')
    assert.equal(await page.evaluate(() => globalThis.flickerState.nodes.every((node) => node.isConnected)), true)
    assert.equal(await page.locator('.main-diff pre').innerText(), await page.evaluate(() => globalThis.flickerState.text))
    await new Promise((resolve) => setTimeout(resolve, 850))
    assert.equal(await page.evaluate(() => globalThis.flickerState.removals), 0)
    assert.equal(await app.evaluate(() => globalThis.refreshResizeCalls), 0)
    assert.equal((await snapshot(task.id)).generation, generation)
    console.log('깜빡임 회귀 검증 통과: 지연된 배경 갱신 중 트리·diff·선택 탭 DOM 유지, 기존 내용 유지, PTY 재생성·불필요 resize 없음.')
  } finally {
    await page.evaluate(() => { globalThis.flickerObserver.disconnect(); delete globalThis.flickerObserver; delete globalThis.flickerState })
    await app.evaluate(({ ipcMain }) => {
      for (const [channel, original] of globalThis.refreshHandlers) { ipcMain.removeHandler(channel); ipcMain.handle(channel, original) }
      delete globalThis.refreshHandlers
    })
  }
}

async function checkRepositoryTree(first, second) {
  const exclude = join(project, '.git', 'info', 'exclude')
  const previousExclude = await readFile(exclude, 'utf8')
  const external = join(fixture, 'external-overview')
  const externalBranch = 'external/ui-overview'
  const generation = (await snapshot(first.id)).generation
  const ignoredPath = 'ignored-ui/nested/cache[1].txt'
  const localPath = 'overview-local.txt'
  const otherPath = 'overview-other.txt'
  await writeFile(exclude, `${previousExclude}\nignored-ui/\n`, 'utf8')
  const nestedRepository = join(first.path, 'ignored-ui', 'nested')
  await mkdir(nestedRepository, { recursive: true })
  const nestedGit = (...args) => execFileSync('git', ['--literal-pathspecs', '-C', nestedRepository, ...args], { windowsHide: true })
  nestedGit('init', '--initial-branch=main')
  await writeFile(join(first.path, ignoredPath), 'IGNORED_UI_BEFORE\n', 'utf8')
  nestedGit('add', '-f', 'cache[1].txt')
  nestedGit('-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'ignored fixture')
  await writeFile(join(first.path, ignoredPath), 'IGNORED_UI_CONTENT\n', 'utf8')
  const cleanRepository = join(first.path, 'ignored-ui', 'zz-clean')
  await mkdir(cleanRepository)
  execFileSync('git', ['-C', cleanRepository, 'init', '--initial-branch=main'], { windowsHide: true })
  await writeFile(join(project, localPath), 'LOCAL_OVERVIEW_CONTENT\n', 'utf8')
  await writeFile(join(second.path, otherPath), 'OTHER_WORKTREE_CONTENT\n', 'utf8')
  git('worktree', 'add', '-b', externalBranch, external)
  await writeFile(join(external, 'external.txt'), 'EXTERNAL_WORKTREE_CONTENT\n', 'utf8')
  const graphRemote = join(fixture, 'graph-remote.git')
  execFileSync('git', ['init', '--bare', '--initial-branch=main', graphRemote], { windowsHide: true })
  const remoteCommit = git('-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid', 'commit-tree', `${baseCommit}^{tree}`, '-p', baseCommit, '-m', 'REMOTE_ONLY_GRAPH').trim()
  const mergeCommit = git('-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid', 'commit-tree', `${baseCommit}^{tree}`, '-p', git('rev-parse', 'HEAD').trim(), '-p', remoteCommit, '-m', 'MERGE_GRAPH').trim()
  git('branch', 'graph-merge', mergeCommit)
  git('remote', 'add', 'graph', graphRemote)
  git('push', 'graph', `${mergeCommit}:refs/heads/main`, `${remoteCommit}:refs/heads/remote-only`)
  git('branch', 'graph/remote-only', remoteCommit)
  const locatorBranches = []
  let locatorTip = mergeCommit
  for (let index = 0; index < 24; index++) {
    locatorTip = git('-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid', 'commit-tree', `${baseCommit}^{tree}`, '-p', locatorTip, '-m', `HIDDEN_TITLE_${index}`).trim()
    const name = `graph-locator/${String(index).padStart(2, '0')}`
    git('branch', name, locatorTip)
    locatorBranches.push(name)
  }
  try {
    const changes = page.getByRole('complementary', { name: '변경 사항', exact: true })
    const refresh = changes.getByRole('button', { name: '변경 사항 새로고침', exact: true })
    const tabs = changes.getByRole('tablist', { name: '변경 사항 저장소', exact: true })
    const mainTab = tabs.getByRole('tab', { name: '메인 레포', exact: true })
    const mainPanel = changes.getByRole('tabpanel', { name: '메인 레포', exact: true })
    const subTab = tabs.getByRole('tab', { name: 'ignored-ui/nested', exact: true })
    const subPanel = changes.getByRole('tabpanel', { name: 'ignored-ui/nested', exact: true })
    const cleanTab = tabs.getByRole('tab', { name: 'ignored-ui/zz-clean', exact: true })
    await refresh.click()
    await cleanTab.waitFor()
    assert.equal(await tabs.getByRole('tab').count(), 3)
    assert.equal(await mainTab.getAttribute('aria-selected'), 'true')
    await mainPanel.getByRole('treeitem', { name: 'src/nested/한글.ts', exact: true }).waitFor()
    assert.equal(await changes.getByRole('treeitem', { name: ignoredPath, exact: true }).count(), 0)
    assert.equal(await subTab.locator('.count').innerText(), '1')

    await mainTab.press('ArrowRight')
    const file = subPanel.getByRole('treeitem', { name: ignoredPath, exact: true })
    await file.waitFor()
    assert.equal(await subTab.getAttribute('aria-selected'), 'true')
    assert.equal(await mainPanel.count(), 0)
    const search = changes.getByRole('textbox', { name: '변경 파일 검색', exact: true })
    await search.fill('한글.ts')
    await subPanel.getByText('검색 결과가 없습니다.', { exact: true }).waitFor()
    await search.fill('cache[1]')
    await file.waitFor()
    await search.fill('')

    const addedPath = 'ignored-ui/nested/added.txt'
    await writeFile(join(first.path, addedPath), 'SUB_REPOSITORY_REFRESH\n', 'utf8')
    await refresh.click()
    await subPanel.getByRole('treeitem', { name: addedPath, exact: true }).waitFor()
    assert.equal(await subTab.locator('.count').innerText(), '2')
    assert.equal(await subTab.getAttribute('aria-selected'), 'true')

    const menu = page.getByRole('menu', { name: '변경 파일 동작', exact: true })
    await withFileActionSpy(async (fileActions) => {
      await file.press('Shift+F10')
      await menu.getByRole('menuitem', { name: '파일 열기', exact: true }).click()
      await until(async () => (await fileActions()).length === 1, '서브 레포 변경 파일 열기')
      assert.deepEqual(await fileActions(), [['open', join(first.path, ignoredPath)]])
    })
    await file.click()
    await page.locator('.agent-panel .main-diff').getByText('-IGNORED_UI_BEFORE', { exact: false }).waitFor()
    await page.locator('.agent-panel .main-diff').getByText('+IGNORED_UI_CONTENT', { exact: false }).waitFor()
    await search.fill('cache[1]')
    await file.evaluate((node) => { globalThis.savedRepositoryRow = node })
    await page.locator('.task-row').and(page.getByTitle(second.path, { exact: true })).click()
    await readyTerminal()
    await page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).click()
    await file.waitFor()
    assert.equal(await subTab.getAttribute('aria-selected'), 'true')
    assert.equal(await search.inputValue(), 'cache[1]')
    assert.equal(await file.evaluate((node) => node === globalThis.savedRepositoryRow), true)
    await page.evaluate(() => { delete globalThis.savedRepositoryRow })
    await page.locator('.agent-panel .main-diff').getByText('+IGNORED_UI_CONTENT', { exact: false }).waitFor()
    await search.fill('')
    await page.getByRole('button', { name: '변경 내용 닫기', exact: true }).click()
    await readyTerminal()
    await cleanTab.click()
    await changes.getByRole('tabpanel', { name: 'ignored-ui/zz-clean', exact: true })
      .getByText('Git 변경 사항이 없습니다', { exact: true }).waitFor()
    await rm(cleanRepository, { recursive: true, force: true })
    await refresh.click()
    await cleanTab.waitFor({ state: 'detached' })
    await mainPanel.getByRole('treeitem', { name: 'src/nested/한글.ts', exact: true }).waitFor()
    assert.equal(await mainTab.getAttribute('aria-selected'), 'true')
    console.log('저장소 탭 UI 검증 통과: 메인·서브 레포 분리, 키보드 전환, 검색·diff·파일 메뉴, 선택 유지·삭제 시 복귀.')
    await page.getByRole('button', { name: '한글 project Git 트리', exact: true }).click()
    const dialog = page.getByRole('dialog', { name: '한글 project · Git 트리', exact: true })
    await dialog.getByRole('heading', { name: '전체 브랜치 트리', exact: true }).waitFor()
    const graph = dialog.getByLabel('모든 브랜치 그래프', { exact: true })
    await graph.locator('[data-branch-ref="refs/remotes/graph/remote-only"]').waitFor()
    await graph.locator(`[data-commit="${mergeCommit}"]`).waitFor()
    const expected = await page.evaluate((path) => window.desktop.inspectRepositoryOverview(path), project)
    assert.equal(await graph.locator('[data-branch-ref]').count(), expected.branches.length)
    assert.equal(await graph.locator('[data-workspace]').count(), expected.workspaces.length)
    assert.equal(await dialog.locator('.repository-details, .main-diff').count(), 0)
    assert.doesNotMatch(await graph.innerText(), /MERGE_GRAPH|REMOTE_ONLY_GRAPH|HIDDEN_TITLE_|LOCAL_OVERVIEW_CONTENT/)
    const picker = dialog.getByRole('combobox', { name: '위치를 추적할 브랜치', exact: true })
    const remoteRef = 'refs/remotes/graph/remote-only'
    const remoteLabel = graph.locator(`[data-branch-ref="${remoteRef}"]`)
    const located = async () => graph.evaluate((element, ref) => {
      if (Number(element.querySelector('.repository-commit-list').style.zoom) < .9) return false
      const target = [...element.querySelectorAll('[data-branch-ref]')].find((node) => node.dataset.branchRef === ref)
      if (!target) return false
      const boundary = element.getBoundingClientRect(), position = target.getBoundingClientRect()
      return position.top >= boundary.top && position.bottom <= boundary.bottom && position.left >= boundary.left && position.right <= boundary.right
    }, remoteRef)
    await dialog.getByRole('button', { name: '전체 맞춤', exact: true }).click()
    await picker.selectOption(remoteRef)
    await until(located, '원격 브랜치 위치 이동')
    assert.equal(await remoteLabel.getAttribute('aria-pressed'), 'true')
    assert.ok(await graph.evaluate((element) => element.scrollTop > 0))
    assert.ok(await graph.locator('.repository-commit-list').evaluate((element) => Number(element.style.zoom) >= .9))
    assert.equal(await graph.locator('.repository-location-ring').count(), 1)
    await graph.evaluate((element) => { element.scrollTop = 0; element.scrollLeft = 0 })
    await dialog.getByRole('button', { name: '선택 브랜치로 이동', exact: true }).click()
    await until(located, '선택한 브랜치로 다시 이동')
    await picker.selectOption('refs/heads/graph/remote-only')
    assert.equal(await remoteLabel.getAttribute('aria-pressed'), 'false')
    assert.equal(await graph.locator('[data-branch-ref="refs/heads/graph/remote-only"]').getAttribute('aria-pressed'), 'true')
    await picker.selectOption(remoteRef)
    await graph.locator(`[data-branch-ref="refs/heads/${externalBranch}"]`).click()
    assert.equal(await graph.locator('[data-branch-ref]').count(), expected.branches.length)
    assert.equal(await graph.locator('[data-workspace]').count(), expected.workspaces.length)
    await dialog.getByRole('textbox', { name: '브랜치 검색', exact: true }).fill(externalBranch)
    assert.equal(await graph.locator('[data-branch-ref]').count(), expected.branches.length)
    assert.ok(await graph.locator('.search-match').count() > 0)
    assert.equal(await graph.locator('[data-workspace]').count(), expected.workspaces.length)
    await dialog.getByRole('textbox', { name: '브랜치 검색', exact: true }).fill('')
    await picker.selectOption(remoteRef)
    const movedCommit = execFileSync('git', ['--git-dir', graphRemote, '-c', 'user.name=UI Test', '-c', 'user.email=test@example.invalid', 'commit-tree', `${baseCommit}^{tree}`, '-p', mergeCommit, '-m', 'MOVED_REMOTE_TITLE'], { windowsHide: true, encoding: 'utf8' }).trim()
    execFileSync('git', ['--git-dir', graphRemote, 'update-ref', 'refs/heads/remote-only', movedCommit], { windowsHide: true })
    execFileSync('git', ['--git-dir', graphRemote, 'update-ref', 'refs/heads/fetched-later', remoteCommit], { windowsHide: true })
    await dialog.getByRole('button', { name: '원격 브랜치 갱신', exact: true }).click()
    await graph.locator('[data-branch-ref="refs/remotes/graph/fetched-later"]').waitFor()
    await until(async () => await graph.getAttribute('data-tracked-commit') === movedCommit && await located(), 'fetch 후 브랜치의 새 위치 추적')
    assert.equal(await graph.getAttribute('data-tracked-ref'), remoteRef)
    assert.equal(await graph.locator('.repository-commit.selected').getAttribute('data-commit'), movedCommit)
    assert.doesNotMatch(await graph.innerText(), /MOVED_REMOTE_TITLE/)
    await page.screenshot({ path: 'artifacts/repository-branch-location.png' })
    await writeFile(join(external, 'later.txt'), 'REFRESHED_OVERVIEW\n', 'utf8')
    await until(async () => await dialog.getByRole('button', { name: 'Git 트리 새로고침', exact: true }).isEnabled(), 'Git 트리 갱신 준비')
    await dialog.getByRole('button', { name: 'Git 트리 새로고침', exact: true }).click()
    await until(async () => await graph.innerText().then((text) => text.includes(externalBranch) && text.includes('변경 2')), 'Worktree 변경 수 갱신')
    await dialog.getByRole('button', { name: '전체 맞춤', exact: true }).click()
    await page.screenshot({ path: 'artifacts/repository-tree.png' })
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setSize(960, 600))
    await dialog.getByRole('button', { name: '전체 맞춤', exact: true }).click()
    await page.screenshot({ path: 'artifacts/repository-tree-compact.png' })
    await until(async () => dialog.evaluate((element) => element.scrollWidth <= element.clientWidth), '최소 창 크기 Git 트리 가로 배치')
    await page.keyboard.press('Escape')
    await dialog.waitFor({ state: 'detached' })
    assert.equal((await snapshot(first.id)).generation, generation)
    assert.equal(git('ls-files', '--', 'ignored-ui/').trim(), '')
    console.log('Git 트리 UI 검증 통과: 제목·내용 없는 전체 형상, 로컬·원격 브랜치 위치 이동·강조·재탐색, fetch 후 새 위치 추적, 동명 브랜치 구분, 검색 중 전체 가지 보존, 무시 파일과 터미널 보존.')
  } catch (cause) {
    console.error('GIT_TREE_FAILURE', cause)
    throw cause
  } finally {
    const close = page.getByRole('button', { name: 'Git 트리 닫기', exact: true })
    if (await close.count()) await close.click()
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setSize(1320, 850))
    await writeFile(exclude, previousExclude, 'utf8')
    await rm(join(first.path, 'ignored-ui'), { recursive: true, force: true })
    await rm(join(project, localPath), { force: true })
    await rm(join(second.path, otherPath), { force: true })
    git('worktree', 'remove', '--force', external)
    git('branch', '-D', externalBranch)
    git('branch', '-D', 'graph-merge')
    git('branch', '-D', 'graph/remote-only')
    for (const branch of locatorBranches) git('branch', '-D', branch)
    git('remote', 'remove', 'graph')
    await tabGroup('파일').click()
    await page.getByRole('tab', { name: '한글.ts', exact: true }).click()
  }
}

async function checkCompactProcessLayout(task) {
  assert.equal(await page.locator('.startup-panel').count(), 0)
  assert.equal(await page.locator('.agent-heading, .terminal-toolbar').count(), 0)
  assert.equal(await page.locator('.process-panel').count(), 1)
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setSize(960, 600))
  try {
    const usage = page.getByRole('region', { name: 'Codex 사용량 한도', exact: true })
    const details = usage.getByRole('button', { name: '사용량 상세 정보', exact: true })
    await usage.getByRole('progressbar', { name: '5시간 남은 사용량', exact: true }).waitFor()
    assert.equal(await details.getAttribute('aria-expanded'), 'false')
    assert.equal(await usage.locator('.usage-reset').count(), 0)
    await usage.getByText('남은 초기화권', { exact: true }).waitFor()
    const nearestExpiry = await page.evaluate(async () => {
      const result = await window.desktop.codexUsage()
      const nearest = result.rateLimitResetCredits.credits.find((credit) => credit.id === 'nearest')
      const date = new Date(nearest.expiresAt * 1000)
      return {
        compact: `${date.getMonth() + 1}/${date.getDate()} 만료`,
        full: date.toLocaleString('ko-KR', {
          month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false,
        }),
      }
    })
    const creditsRow = usage.locator('.usage-credits .usage-row')
    const expiry = creditsRow.locator('strong span')
    assert.equal(await creditsRow.locator('strong').innerText(), `3개 · ${nearestExpiry.compact}`)
    assert.equal(await expiry.getAttribute('title'), `먼저 만료되는 초기화권 · ${nearestExpiry.full} 만료`)
  await until(async () => creditsRow.evaluate((row) => {
      const label = row.querySelector('span').getBoundingClientRect()
      const value = row.querySelector('strong').getBoundingClientRect()
      return Math.abs(label.y - value.y) < 2 && value.height < 20 && row.scrollWidth <= row.clientWidth
    }), '초기화권 개수와 가장 가까운 만료일 한 줄 표시 및 창 크기 반영')
    const compactHeight = (await usage.boundingBox()).height
    assert.ok(compactHeight <= 190, `접힌 사용량 영역이 너무 큽니다: ${compactHeight}px`)
    await details.click()
    assert.equal(await details.getAttribute('aria-expanded'), 'true')
    await usage.getByText('가장 가까운 사용 기간', { exact: true }).scrollIntoViewIfNeeded()
    assert.equal(await usage.locator('.usage-reset').count(), 3)
    assert.ok((await usage.boundingBox()).height > compactHeight + 50)
    assert.equal(await page.getByRole('button', { name: '설정', exact: true }).isVisible(), true)
    await details.click()
    assert.equal(await usage.locator('.usage-reset').count(), 0)
    assert.equal(await expiry.innerText(), nearestExpiry.compact)
    assert.equal(await expiry.isVisible(), true)
    const density = await page.evaluate(() => {
      const list = document.querySelector('.project-list').getBoundingClientRect()
      const heading = document.querySelector('.repository-changes-view:not([hidden]) .changes-heading').getBoundingClientRect()
      const tabs = document.querySelector('.agent-tabs-bar').getBoundingClientRect()
      return { listHeight: list.height, headingHeight: heading.height, tabsHeight: tabs.height,
        overflow: document.documentElement.scrollWidth > innerWidth }
    })
    assert.ok(density.listHeight >= 275, JSON.stringify(density))
    assert.equal(density.headingHeight, density.tabsHeight)
    assert.equal(density.overflow, false)
    const historyButton = usage.getByRole('button', { name: 'Codex 사용 가치 상세' })
    await historyButton.getByText('$2.00', { exact: true }).waitFor()
    await historyButton.click()
    const historyDialog = page.getByRole('dialog', { name: 'Codex 사용 가치', exact: true })
    const historyDays = historyDialog.getByRole('table', { name: '일별 Codex 사용량', exact: true })
    await historyDays.getByRole('cell', { name: '1,000,000', exact: true }).waitFor()
    await historyDialog.getByRole('combobox').selectOption('lastMonth')
    await historyDays.getByRole('cell', { name: '$0.80', exact: true }).waitFor()
    const periods = historyDialog.getByRole('combobox').locator('option')
    assert.deepEqual(await periods.allTextContents(), ['이번 달', '지난달', '최근 7일', '최근 30일'])
    await historyDialog.getByRole('button', { name: '닫기', exact: true }).click()
    await historyDialog.waitFor({ state: 'hidden' })
    await until(async () => page.evaluate(() => {
      const host = document.querySelector('.task-terminal-slot:not([hidden]) .terminal-host')
      const screen = host?.querySelector('.xterm-screen')
      return !!screen && screen.getBoundingClientRect().bottom <= host.getBoundingClientRect().bottom + 1
    }), '작은 창 터미널 행 맞춤')
    const layout = await page.evaluate(() => {
      const host = document.querySelector('.task-terminal-slot:not([hidden]) .terminal-host')
      const screen = host.querySelector('.xterm-screen')
      const process = document.querySelector('.process-panel')
      const rect = (element) => { const value = element.getBoundingClientRect(); return { top: value.top, bottom: value.bottom, height: value.height } }
      return { host: rect(host), screen: rect(screen), process: rect(process), viewport: innerHeight, footer: !!document.querySelector('.terminal-footer') }
    })
    assert.ok(layout.host.height >= 170, JSON.stringify(layout))
    assert.ok(layout.screen.bottom <= layout.process.top + 1, JSON.stringify(layout))
    assert.ok(layout.process.bottom <= layout.viewport + 1, JSON.stringify(layout))
    assert.ok(layout.process.height <= 181, JSON.stringify(layout))
    assert.equal(layout.footer, false)
    await command('COMPACT_PROCESS_INPUT_OK')
    await waitOutput(task.id, 'COMPACT_PROCESS_INPUT_OK')
    await waitScreen('COMPACT_PROCESS_INPUT_OK')
    await page.screenshot({ path: 'artifacts/process-panel-compact.png' })
    if (process.argv.includes('--compact-only')) {
      for (const theme of ['light', 'dark']) {
        const nextThemeButton = theme === 'light' ? '라이트 테마' : '다크 테마'
        await page.getByRole('button', { name: nextThemeButton, exact: true }).click()
        await until(async () => page.evaluate((theme) => {
          const viewport = document.querySelector('.task-terminal-slot:not([hidden]) .xterm-viewport')
          return getComputedStyle(viewport).backgroundColor === (theme === 'dark' ? 'rgb(24, 24, 27)' : 'rgb(255, 255, 255)')
        }, theme), `${theme} 터미널 viewport 배경`)
        console.log('TERMINAL VIEWPORT', theme, await page.locator('.task-terminal-slot:not([hidden]) .xterm-viewport').evaluate((element) => getComputedStyle(element).backgroundColor))
        await page.screenshot({ path: `artifacts/process-panel-compact-${theme}.png` })
      }
    }
  } catch (cause) {
    console.error('COMPACT METRICS', await page.evaluate(() => Object.fromEntries(['.agent-task-content', '.task-terminal-slot:not([hidden])', '.task-terminal-slot:not([hidden]) .task-terminal', '.task-terminal-slot:not([hidden]) .terminal-host', '.task-terminal-slot:not([hidden]) .xterm', '.task-terminal-slot:not([hidden]) .xterm-screen', '.process-panel'].map((selector) => {
      const element = document.querySelector(selector)
      const rect = element?.getBoundingClientRect()
      const style = element && getComputedStyle(element)
      return [selector, rect && { top: rect.top, bottom: rect.bottom, height: rect.height, cssHeight: style.height, minHeight: style.minHeight, padding: style.padding, flex: style.flex }]
    }))))
    await page.screenshot({ path: 'artifacts/process-panel-compact-failure.png' })
    throw cause
  } finally {
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setSize(1320, 850))
  }
}

async function checkPeriodicTabs() {
  const task = (await tasks())[0]
  await page.locator('.task-row').and(page.getByTitle(task.path, { exact: true })).click()
  await app.close()
  app = await launch({ LITE_IDE_FIXTURE_TAB_POLLING: '1' })
  page = await app.firstWindow()
  observeErrors(page)
  page.setDefaultTimeout(15000)
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setSize(960, 600))
  await readyTerminal()
  const childTab = page.getByRole('tab', { name: '서브 · 완료한 현재 검증 담당', exact: true })
  await tabGroup('서브').click()
  await childTab.waitFor()
  await childTab.click()
  await until(async () => childTab.locator('.session-indicator.completed').count(), '완료한 자식 탭 초기 관찰')
  await app.evaluate(({ ipcMain, BrowserWindow }) => {
    globalThis.periodicSessionsHandler = ipcMain._invokeHandlers.get('codex:sessions')
    globalThis.periodicObserveHandler = ipcMain._invokeHandlers.get('codex:observe-sessions')
    globalThis.periodicSessionCalls = 0
    globalThis.periodicSessionLists = 0
    ipcMain.removeHandler('codex:sessions')
    ipcMain.handle('codex:sessions', async (event, ...args) => {
      globalThis.periodicSessionLists++
      return globalThis.periodicSessionsHandler(event, ...args)
    })
    ipcMain.removeHandler('codex:observe-sessions')
    ipcMain.handle('codex:observe-sessions', async (event, workspace) => {
      const background = globalThis.periodicBackgroundSession
      if (background && workspace === background.workspace) {
        globalThis.periodicBackgroundObserved = true
        BrowserWindow.getAllWindows()[0].webContents.send('codex:session', {
          ...background, status: 'completed', updatedAt: background.updatedAt + 1,
        })
        return
      }
      const result = await globalThis.periodicObserveHandler(event, workspace)
      if (result !== undefined) throw new Error('세션 관찰 응답에 전체 기록이 포함됐습니다.')
      globalThis.periodicSessionCalls++
    })
  })
  try {
    await page.evaluate(async () => {
      globalThis.originalHidden = Object.getOwnPropertyDescriptor(document, 'hidden')
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => false })
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
      const list = document.querySelector('[role="tablist"][aria-label="작업 탭"]')
      list.style.maxWidth = '130px'
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
      const read = () => ({
        scrollLeft: list.scrollLeft, width: list.clientWidth, height: list.clientHeight, scrollWidth: list.scrollWidth,
        tabs: [...list.querySelectorAll('[role="tab"]')].map((tab) => {
          const rect = tab.getBoundingClientRect()
          return { id: tab.id, label: tab.getAttribute('aria-label'), title: tab.title, selected: tab.getAttribute('aria-selected'), state: tab.querySelector('.session-indicator')?.getAttribute('data-state'), x: rect.x, y: rect.y, width: rect.width, height: rect.height }
        }),
      })
      globalThis.readPeriodicTabs = read
      globalThis.periodicTabBaseline = read()
      globalThis.periodicTabNodes = [...list.querySelectorAll('[role="tab"]')]
      globalThis.periodicTabSamples = [read()]
      globalThis.periodicTabTimer = setInterval(() => globalThis.periodicTabSamples.push(read()), 50)
      globalThis.periodicTabObserver = new MutationObserver(() => globalThis.periodicTabSamples.push(read()))
      globalThis.periodicTabObserver.observe(list, { attributes: true, childList: true, subtree: true, characterData: true })
    })
    await until(() => app.evaluate(() => globalThis.periodicSessionCalls >= 2), '실제 4초 세션 주기 조회 2회')
    assert.equal(await app.evaluate(() => globalThis.periodicSessionLists), 0)
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))))
    const measured = await page.evaluate(() => {
      clearInterval(globalThis.periodicTabTimer)
      globalThis.periodicTabObserver.disconnect()
      return { baseline: globalThis.periodicTabBaseline, samples: globalThis.periodicTabSamples, sameNodes: globalThis.periodicTabNodes.every((node) => node.isConnected) }
    })
    assert.equal(measured.sameNodes, true)
    assert.ok(measured.baseline.scrollWidth > measured.baseline.width, '가로 스크롤이 있는 좁은 탭에서 검증합니다.')
    for (const sample of measured.samples) assert.deepEqual(sample, measured.baseline, '주기 조회가 탭 이름·상태·크기·선택·스크롤을 바꾸지 않아야 합니다.')
    // 정상적인 새 실행과 완료도 상태 표시만 바꾸고 다른 탭을 밀지 않습니다.
    const child = await page.evaluate(async (path) => (await window.desktop.listSessions(path)).find((session) => session.threadId === 'polling-child'), task.path)
    const geometry = (value) => ({ ...value, tabs: value.tabs.map(({ state, ...tab }) => tab) })
    const closeChild = page.getByRole('button', { name: '서브 · 완료한 현재 검증 담당 탭 닫기', exact: true })
    const publishSession = (session) => app.evaluate(({ BrowserWindow }, value) =>
      BrowserWindow.getAllWindows()[0].webContents.send('codex:session', value), session)
    for (const status of ['running', 'completed']) {
      await publishSession({ ...child, status, updatedAt: Date.now() })
      await until(async () => childTab.locator(`.session-indicator.${status}`).count(), `정상 상태 ${status} 표시`)
      assert.equal(await closeChild.count(), status === 'completed' ? 1 : 0)
      assert.deepEqual(geometry(await page.evaluate(() => globalThis.readPeriodicTabs())), geometry(measured.baseline))
    }
    await page.screenshot({ path: 'artifacts/periodic-tabs-stable.png' })
    console.log('주기적 탭 회귀 통과: 실제 4초 polling 2회에서 이름·상태·DOM·위치·너비·선택·스크롤 고정, 정상 상태 변경 시에도 탭 폭 유지.')

    await closeChild.press('Enter')
    await childTab.waitFor({ state: 'detached' })
    assert.equal(await page.getByRole('tab', { name: task.name, exact: true }).getAttribute('aria-selected'), 'true')
    await until(async () => (await tasks())[0].dismissedSubagentTabs?.[child.id] === child.turnId, '닫은 탭 저장')
    const pollCount = await app.evaluate(() => globalThis.periodicSessionCalls)
    await until(() => app.evaluate((_, count) => globalThis.periodicSessionCalls > count, pollCount), '탭을 닫은 뒤 주기 조회')
    assert.equal(await tabGroup('서브').isDisabled(), true)
    await publishSession({ ...child, status: 'running', turnId: 'followup-polling-turn', updatedAt: Date.now() })
    await tabGroup('서브').click()
    await childTab.waitFor()
    assert.equal(await closeChild.count(), 0)
    await until(async () => !(await tasks())[0].dismissedSubagentTabs?.[child.id], '후속 작업 시 닫은 탭 기록 해제')

    const finishedAt = Date.now() - 15 * 24 * 60 * 60 * 1000
    await publishSession({ id: 'old-completed-session', workspace: task.path, title: '15일 전 종료 세션',
      status: 'completed', finishedAt, updatedAt: Date.now(), requests: [], messages: [] })
    const oldTab = page.getByRole('tab', { name: '세션 · 15일 전 종료 세션', exact: true })
    await tabGroup('메인').click()
    const saveRetention = async (days) => {
      await page.getByRole('button', { name: '설정', exact: true }).click()
      const settings = page.getByRole('dialog', { name: '설정', exact: true })
      const input = settings.getByRole('spinbutton', { name: '자동 정리 기간 (일)', exact: true })
      await input.waitFor()
      if (days === 21) assert.equal(await input.inputValue(), '14')
      await input.fill(String(days))
      await settings.getByRole('button', { name: '정리 기간 저장', exact: true }).click()
      await settings.getByText('세션 탭 정리 기간을 저장했습니다.', { exact: true }).waitFor()
      await settings.getByRole('button', { name: '닫기', exact: true }).click()
      assert.equal(await page.evaluate(async () => (await window.desktop.getSettings()).sessionTabRetentionDays), days)
    }
    await saveRetention(21)
    await oldTab.waitFor()
    await saveRetention(14)
    await oldTab.waitFor({ state: 'detached' })
    await tabGroup('서브').click()
    await childTab.waitFor()
    console.log('세션 탭 정리 검증 통과: 완료 탭 수동 닫기, 조회 후 유지, 후속 작업에서 재표시, 설정 기간에 따른 자동 정리.')

    const active = { ...child, id: 'z-sort-active', nickname: '정렬 실행', status: 'running', updatedAt: Date.now() }
    const waiting = { ...active, id: 'm-sort-waiting', nickname: '정렬 대기', status: 'waiting' }
    const ended = { ...active, id: 'v-sort-ended', nickname: '정렬 완료', status: 'completed' }
    for (const session of [ended, waiting, active]) await publishSession(session)
    const sortTabs = page.getByRole('tablist', { name: '작업 탭' }).getByRole('tab', { name: /^서브 · 정렬/ })
    const labels = () => sortTabs.evaluateAll((tabs) => tabs.map((tab) => tab.getAttribute('aria-label')))
    const activeTab = sortTabs.filter({ hasText: '정렬 실행' })
    await activeTab.click()
    assert.deepEqual(await labels(), ['서브 · 정렬 실행', '서브 · 정렬 대기', '서브 · 정렬 완료'])
    await publishSession({ ...active, status: 'completed' })
    await until(async () => (await labels()).join('|') === '서브 · 정렬 대기|서브 · 정렬 완료|서브 · 정렬 실행', '상태가 바뀐 서브 탭 재정렬')
    assert.equal(await activeTab.getAttribute('aria-selected'), 'true')
    await tabGroup('메인').click()
    assert.equal(await sortTabs.count(), 0)
    await tabGroup('서브').click()
    assert.equal(await activeTab.getAttribute('aria-selected'), 'true')
    console.log('탭 그룹 검증 통과: 메인·서브·파일 전환, 실행 우선 정렬과 탭 선택 복원.')

    const subagentTab = (name) => page.getByRole('tab', { name: `서브 · ${name}`, exact: true })
    const closeSubagentTab = (name) => page.getByRole('button', { name: `서브 · ${name} 탭 닫기`, exact: true })
    await subagentTab(ended.nickname).click()
    await closeSubagentTab(ended.nickname).click()
    await subagentTab(ended.nickname).waitFor({ state: 'detached' })
    assert.equal(await activeTab.getAttribute('aria-selected'), 'true')

    const interrupted = { ...ended, id: 'y-sort-interrupted', nickname: '일괄 중단', status: 'interrupted' }
    const failed = { ...ended, id: 'w-sort-failed', nickname: '일괄 실패', status: 'failed' }
    const running = { ...active, id: 'x-sort-running', nickname: '별도 실행' }
    for (const session of [interrupted, failed, running]) await publishSession(session)
    await subagentTab(interrupted.nickname).waitFor()
    await closeSubagentTab(active.nickname).click()
    await activeTab.waitFor({ state: 'detached' })
    assert.equal(await subagentTab(interrupted.nickname).getAttribute('aria-selected'), 'true')

    const closeFinished = page.getByRole('button', { name: '종료된 서브에이전트 일괄 닫기', exact: true })
    await closeFinished.click()
    for (const session of [interrupted, failed]) await subagentTab(session.nickname).waitFor({ state: 'detached' })
    assert.equal(await tabGroup('서브').getAttribute('aria-pressed'), 'true')
    assert.equal(await subagentTab(waiting.nickname).getAttribute('aria-selected'), 'true')
    assert.equal(await subagentTab(running.nickname).count(), 1)
    await until(async () => {
      const dismissals = (await tasks()).find((item) => item.id === task.id).dismissedSubagentTabs
      return Object.hasOwn(dismissals, interrupted.id) && Object.hasOwn(dismissals, failed.id) &&
        !Object.hasOwn(dismissals, running.id) && !Object.hasOwn(dismissals, waiting.id)
    }, '종료된 서브에이전트 일괄 닫기 저장')
    console.log('서브에이전트 탭 닫기 검증 통과: 다음·이전 탭 선택, 종료된 탭 일괄 닫기, 실행·대기 탭 유지.')

    const background = (await tasks()).find((item) => item.id !== task.id)
    assert.ok(background)
    assert.equal(!!(await snapshot(background.id))?.running, false)
    const backgroundSession = { ...child, id: 'background-subagent', threadId: 'background-subagent-thread',
      workspace: background.path, status: 'running', updatedAt: Date.now() }
    await app.evaluate((_, session) => { globalThis.periodicBackgroundSession = session }, backgroundSession)
    await publishSession(backgroundSession)
    await until(() => app.evaluate(() => globalThis.periodicBackgroundObserved), '터미널 없는 백그라운드 작업의 활성 서브에이전트 조회')
  } finally {
    await page.evaluate(() => {
      clearInterval(globalThis.periodicTabTimer)
      globalThis.periodicTabObserver?.disconnect()
      if (globalThis.originalHidden) Object.defineProperty(document, 'hidden', globalThis.originalHidden)
      else delete document.hidden
    })
    await app.evaluate(({ ipcMain }) => {
      ipcMain.removeHandler('codex:sessions')
      ipcMain.handle('codex:sessions', globalThis.periodicSessionsHandler)
      ipcMain.removeHandler('codex:observe-sessions')
      ipcMain.handle('codex:observe-sessions', globalThis.periodicObserveHandler)
      delete globalThis.periodicSessionsHandler
      delete globalThis.periodicObserveHandler
      delete globalThis.periodicSessionLists
      delete globalThis.periodicBackgroundSession
      delete globalThis.periodicBackgroundObserved
    })
  }
}

async function checkRemoteCursor() {
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].webContents.setBackgroundThrottling(false))
  const host = page.locator('.task-terminal-slot:not([hidden]) .terminal-host')
  for (const [commandText, style] of [['/cursor-block', 'block'], ['/cursor-underline', 'underline'], ['/cursor-bar', 'bar'], ['/cursor-enable', 'bar'], ['/cursor-fragment', 'bar']]) {
    await command(commandText)
    await waitScreen(`CURSOR_DONE:${commandText}`)
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))))
    await until(async () => host.locator(`.xterm-cursor-${style}`).count(), `원격 커서 ${style}`)
    assert.equal(await host.locator('.xterm-cursor-blink').count(), 0)
  }
  await command('/cursor-position')
  await waitScreen('CURSOR_DONE:/cursor-position')
  await until(async () => host.evaluate((element) => {
    const cursor = element.querySelector('.xterm-cursor')
    const row = element.querySelector('.xterm-rows')?.children[1]
    return !!cursor && !!row && Math.abs(cursor.getBoundingClientRect().top - row.getBoundingClientRect().top) < 1
  }), '원격 커서 위치 보존')
  await command('/cursor-restore')
  await waitScreen('CURSOR_DONE:/cursor-restore')
  await command('/cursor-hide')
  await waitScreen('CURSOR_DONE:/cursor-hide')
  await until(async () => await host.locator('.xterm-cursor').count() === 0, 'CLI 커서 숨김')
  await command('/cursor-show')
  await waitScreen('CURSOR_DONE:/cursor-show')
  await until(async () => await host.locator('.xterm-cursor').count() === 1, 'CLI 커서 표시')
  assert.equal(await host.locator('.xterm-cursor-blink').count(), 0)
  for (const [runIndex, mode] of ['focused', 'blurred', 'composition'].entries()) {
    await host.evaluate((element) => {
      globalThis.cursorFrames = []
      const sample = () => {
        globalThis.cursorFrames.push(!!element.querySelector('.xterm-cursor'))
      }
      globalThis.cursorObserver = new MutationObserver(sample)
      globalThis.cursorObserver.observe(element.querySelector('.xterm-rows'), { childList: true, subtree: true, attributes: true })
    })
    try {
      await command('/cursor-redraw')
      if (mode === 'blurred') await host.locator('textarea').evaluate((element) => element.blur())
      if (mode === 'composition') {
        await host.locator('textarea').evaluate((element) => {
          element.value = ''
          element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true, data: '' }))
          element.value = '한'
          element.dispatchEvent(new CompositionEvent('compositionupdate', { bubbles: true, data: '한' }))
        })
        const appearance = await host.evaluate((element) => {
          const composition = element.querySelector('.composition-view')
          return {
            active: composition.classList.contains('active'),
            text: composition.textContent,
            background: getComputedStyle(composition).backgroundColor,
            terminalBackground: getComputedStyle(element.querySelector('.xterm-viewport')).backgroundColor,
            color: getComputedStyle(composition).color,
            terminalColor: getComputedStyle(element.querySelector('.xterm-rows')).color,
            caret: getComputedStyle(element.querySelector('textarea')).caretColor,
          }
        })
        assert.equal(appearance.active, true)
        assert.equal(appearance.text, '한')
        assert.equal(appearance.background, appearance.terminalBackground)
        assert.equal(appearance.color, appearance.terminalColor)
        assert.equal(appearance.caret, 'rgba(0, 0, 0, 0)')
      }
      await waitScreen('CURSOR_DONE:/cursor-redraw')
      // 이전 실행의 완료 표시로 조기 종료하지 않고 이번 다시 그리기까지 측정합니다.
      await until(async () => (await terminalText()).split('CURSOR_DONE:/cursor-redraw').length - 1 >= runIndex + 1, '분할된 커서 다시 그리기')
      const frames = await page.evaluate(() => globalThis.cursorFrames)
      assert.ok(frames.length > 0, '커서 렌더링을 측정해야 합니다.')
      assert.equal(frames.filter((visible) => !visible).length, 0, `분할된 숨김/표시 중 커서가 사라집니다 (${mode}).`)
    } finally {
      await page.evaluate(() => globalThis.cursorObserver.disconnect())
      if (mode === 'composition') {
        await host.locator('textarea').evaluate((element) => element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '한' })))
        await page.keyboard.press('Control+c')
      }
    }
  }
  console.log('커서 회귀 통과: blink 요청·분할된 다시 그리기를 포커스/비포커스/한글 조합 중 검증, 조합 색상 일치, 위치 이동·실제 숨김·표시 보존.')
}

async function setupFocusedTerminal() {
  await app.evaluate(({ dialog }, path) => { dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] }) }, project)
  await page.evaluate(() => window.desktop.openProject())
  await page.reload()
  await page.locator('.project-name').filter({ hasText: '한글 project' }).waitFor()
  await createDraftTask()
  return (await tasks())[0]
}

async function checkMiddleInsertion(task) {
  await app.evaluate(({ ipcMain }) => {
    globalThis.middleInputHandler = ipcMain._invokeHandlers.get('terminal:write')
    globalThis.middleInputWrites = []
    ipcMain.removeHandler('terminal:write')
    ipcMain.handle('terminal:write', (_event, id, data) => globalThis.middleInputWrites.push({ id, data }))
  })
  try {
    for (const [keys, movement, modifiers] of [
      [['ArrowLeft', 'ArrowLeft'], '\x1b[D\x1b[D', {}],
      [['Home'], '\x1b[H', { shiftKey: true }],
      [['ArrowLeft', 'ArrowLeft', 'ArrowRight'], '\x1b[D\x1b[D\x1b[C', { ctrlKey: true }],
    ]) {
      await app.evaluate(() => { globalThis.middleInputWrites = [] })
      const input = page.locator('[aria-label="작업 터미널 입력"]:visible')
      await input.evaluate((element) => { element.value = ''; element.setSelectionRange(0, 0) })
      await input.focus()
      await page.keyboard.type('abcd')
      for (const key of keys) await page.keyboard.press(key)
      await page.keyboard.type('X')
      const caret = await input.evaluate((element) => ({ length: element.value.length, position: element.selectionStart }))
      assert.equal(caret.position, caret.length, '숨겨진 textarea caret는 끝을 유지하고 실제 이동은 PTY에만 전달합니다.')
      await input.evaluate(async (element, modifiers) => {
        element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true, data: '' }))
        element.setRangeText('한글', element.selectionStart, element.selectionEnd, 'end')
        element.dispatchEvent(new CompositionEvent('compositionupdate', { bubbles: true, data: '한글' }))
        await new Promise((resolve) => setTimeout(resolve, 0))
        element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '한글' }))
        element.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'Enter', code: 'Enter', keyCode: 13, which: 13, ...modifiers }))
        element.dispatchEvent(new KeyboardEvent('keyup', { bubbles: true, key: 'Enter', code: 'Enter', keyCode: 13, which: 13, ...modifiers }))
        await new Promise((resolve) => setTimeout(resolve, 30))
      }, modifiers)
      const enter = modifiers.shiftKey || modifiers.ctrlKey
        ? process.platform === 'win32'
          ? `\x1b[13;28;13;1;${modifiers.shiftKey ? 16 : 8};1_\x1b[13;28;13;0;${modifiers.shiftKey ? 16 : 8};1_`
          : `\x1b[13;${modifiers.shiftKey ? 2 : 5}u`
        : '\r'
      const writes = await app.evaluate(() => globalThis.middleInputWrites)
      assert.ok(writes.every((entry) => entry.id === task.id))
      assert.equal(writes.map((entry) => entry.data).join(''), `abcd${movement}X한글${enter}`)
    }
    console.log('중간 입력 회귀 통과: Left/Home/Right는 PTY로 유지, ASCII·한글 삽입 후 Enter/Shift+Enter/Ctrl+Enter 손실·중복 없음.')
  } finally {
    await app.evaluate(({ ipcMain }) => { ipcMain.removeHandler('terminal:write'); ipcMain.handle('terminal:write', globalThis.middleInputHandler); delete globalThis.middleInputHandler })
  }
}

async function checkSettingsLayout() {
  const previousTheme = await page.evaluate(() => document.documentElement.classList.contains('dark') ? 'dark' : 'light')
  await page.getByRole('button', { name: '설정', exact: true }).click()
  const settings = page.getByRole('dialog', { name: '설정', exact: true })
  try {
    await settings.getByRole('combobox', { name: '알림음', exact: true }).waitFor()
    for (const [width, height] of [[960, 600], [1320, 850]]) {
      await app.evaluate(({ BrowserWindow }, [width, height]) => BrowserWindow.getAllWindows()[0].setSize(width, height), [width, height])
      for (const theme of ['light', 'dark']) {
        await settings.getByRole('tab', { name: '일반', exact: true }).click()
        await settings.getByRole('combobox', { name: '설정 테마', exact: true }).selectOption(theme)
        for (const [tab, name] of [['general', '일반'], ['browser', '브라우저'], ['project', '프로젝트'], ['about', '프로그램 정보']]) {
          await settings.getByRole('tab', { name, exact: true }).click()
          const layout = await settings.evaluate((dialog) => {
            const content = dialog.querySelector('.settings-content')
            const rect = dialog.getBoundingClientRect()
            return { top: rect.top, bottom: rect.bottom, viewport: innerHeight,
              overflowX: content.scrollWidth > content.clientWidth + 1,
              overflowY: content.scrollHeight > content.clientHeight + 1 }
          })
          assert.ok(layout.top >= 0 && layout.bottom <= layout.viewport, JSON.stringify(layout))
          assert.equal(layout.overflowX, false, `${tab} ${width}px 가로 넘침`)
          if (tab !== 'project') assert.equal(layout.overflowY, false, `${tab} ${width}px 불필요한 세로 스크롤`)
          if (tab === 'project') {
            const help = settings.locator('.settings-help')
            await help.locator('summary').click()
            await settings.locator('.settings-content').evaluate((content) => { content.scrollTop = content.scrollHeight })
            const footer = await settings.locator('.settings-footer').boundingBox()
            const save = await settings.getByRole('button', { name: '저장', exact: true }).boundingBox()
            assert.ok(save.y >= footer.y && save.y + save.height <= footer.y + footer.height)
            await help.locator('summary').click()
            await settings.locator('.settings-content').evaluate((content) => { content.scrollTop = 0 })
          }
          await page.screenshot({ path: `artifacts/settings-${tab}-${theme}-${width}.png` })
        }
      }
    }
    await settings.getByRole('tab', { name: '프로젝트', exact: true }).click()
    const save = settings.getByRole('button', { name: '저장', exact: true })
    await until(() => save.isEnabled(), '설정 저장 준비')
    await save.click()
    await settings.getByRole('status').filter({ hasText: '프로젝트 기본값을 저장했습니다.' }).waitFor()
    await settings.getByRole('tab', { name: '일반', exact: true }).click()
    await settings.getByRole('combobox', { name: '설정 테마', exact: true }).selectOption(previousTheme)
    console.log('설정 레이아웃 검증 통과: 960×600·1320×850, 라이트·다크, 일반·프로젝트·프로그램 정보, 고정 저장 버튼과 실제 저장.')
  } finally {
    await settings.getByRole('button', { name: '닫기', exact: true }).click()
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setSize(1320, 850))
  }
}

async function checkSettingsUpdate(settings) {
  await app.evaluate(({ ipcMain, BrowserWindow }) => {
    const channels = ['app:update-check', 'app:update-start', 'app:update-download', 'app:update-install']
    globalThis.updateOriginalHandlers = channels.map(channel => [channel, ipcMain._invokeHandlers.get(channel)])
    globalThis.updateCalls = []
    globalThis.updateTestVersion = true
    const publish = (status) => {
      const state = { status, currentVersion: '0.1.0', canInstall: false,
        ...(status === 'current' ? {} : { version: '0.2.0' }) }
      BrowserWindow.getAllWindows()[0].webContents.send('app:update', state)
      return state
    }
    for (const channel of channels) {
      ipcMain.removeHandler(channel)
      ipcMain.handle(channel, async () => {
        globalThis.updateCalls.push(channel)
        if (channel === 'app:update-check') return publish(globalThis.updateTestVersion ? 'available' : 'current')
        if (channel === 'app:update-start') {
          publish('downloading')
          await new Promise(resolve => setTimeout(resolve, 200))
          return publish('downloaded')
        }
        throw new Error('개별 다운로드·설치 API를 호출하면 안 됩니다.')
      })
    }
  })
  try {
    await settings.getByRole('button', { name: '업데이트 확인 및 설치', exact: true }).click()
    await settings.getByText('다운로드와 무결성 검증이 완료되었습니다.', { exact: true }).waitFor()
    assert.deepEqual(await app.evaluate(() => globalThis.updateCalls), ['app:update-check', 'app:update-start'])
    assert.equal(await settings.getByRole('button', { name: '업데이트', exact: true }).isDisabled(), true)
    assert.equal(await settings.getByRole('button', { name: '종료하고 설치', exact: true }).count(), 0)
    // 최신 버전이면 확인만 하고 다운로드·설치 요청을 보내지 않습니다.
    await app.evaluate(({ BrowserWindow }) => {
      globalThis.updateCalls = []
      globalThis.updateTestVersion = false
      BrowserWindow.getAllWindows()[0].webContents.send('app:update', { status: 'idle', currentVersion: '0.1.0', canInstall: false })
    })
    await settings.getByRole('button', { name: '업데이트 확인 및 설치', exact: true }).click()
    await settings.getByText('사용 가능한 새 업데이트가 없습니다.', { exact: true }).waitFor()
    assert.deepEqual(await app.evaluate(() => globalThis.updateCalls), ['app:update-check'])
    console.log('설정 업데이트 검증 통과: 한 번 클릭으로 확인→통합 업데이트 호출, 개발 실행 설치 차단, 최신 버전은 설치하지 않음.')
  } finally {
    await app.evaluate(({ ipcMain, BrowserWindow }) => {
      for (const [channel, handler] of globalThis.updateOriginalHandlers) {
        ipcMain.removeHandler(channel)
        ipcMain.handle(channel, handler)
      }
      BrowserWindow.getAllWindows()[0].webContents.send('app:update', { status: 'idle', currentVersion: '0.1.0', canInstall: false })
      delete globalThis.updateOriginalHandlers
      delete globalThis.updateCalls
      delete globalThis.updateTestVersion
    })
  }
}


async function checkRepositoryFailure(first, second) {
  const name = 'only-first-regression.txt'
  await writeFile(join(first.path, name), 'first only', 'utf8')
  await page.getByRole('button', { name: '변경 사항 새로고침' }).click()
  await page.getByRole('treeitem', { name, exact: true }).waitFor()
  await app.evaluate(({ ipcMain }, target) => {
    const channels = ['repository:inspect', 'repository:sub-repositories']
    let finishInspection
    const inspecting = new Promise((resolve) => { finishInspection = resolve })
    const failure = { started: false, subRepositoryRequests: 0, finishInspection, handlers: new Map() }
    globalThis.repositoryFailure = failure
    for (const channel of channels) {
      const original = ipcMain._invokeHandlers.get(channel)
      failure.handlers.set(channel, original)
      ipcMain.removeHandler(channel)
      ipcMain.handle(channel, async (event, path) => {
        if (path === target) {
          if (channel === 'repository:inspect') {
            failure.started = true
            await inspecting
            throw new Error('REPOSITORY_FAILURE_REGRESSION')
          }
          failure.subRepositoryRequests++
        }
        return original(event, path)
      })
    }
  }, second.path)
  try {
    await page.locator('.task-row').and(page.getByTitle(second.path, { exact: true })).click()
    await until(() => app.evaluate(() => globalThis.repositoryFailure.started), '작업의 저장소 확인 시작')
    const changes = page.getByRole('complementary', { name: '변경 사항', exact: true })
    await changes.getByText('변경 사항 확인 중', { exact: true }).waitFor()
    assert.equal(await app.evaluate(() => globalThis.repositoryFailure.subRepositoryRequests), 0)
    await app.evaluate(() => globalThis.repositoryFailure.finishInspection())
    await page.getByText(/REPOSITORY_FAILURE_REGRESSION/).waitFor()
    assert.equal(await app.evaluate(() => globalThis.repositoryFailure.subRepositoryRequests), 0)
    assert.equal(await page.getByRole('treeitem', { name, exact: true }).count(), 0)
  } finally {
    await app.evaluate(({ ipcMain }) => {
      const failure = globalThis.repositoryFailure
      failure.finishInspection()
      for (const [channel, original] of failure.handlers) {
        ipcMain.removeHandler(channel)
        ipcMain.handle(channel, original)
      }
      delete globalThis.repositoryFailure
    })
    await rm(join(first.path, name))
    await page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).click()
    await readyTerminal()
  }
}

async function checkUsageReconnect() {
  await app.evaluate(({ ipcMain }) => {
    const original = ipcMain._invokeHandlers.get('codex:status')
    globalThis.usageReconnectTest = { original, calls: 0 }
    ipcMain.removeHandler('codex:status')
    ipcMain.handle('codex:status', (event) => {
      if (++globalThis.usageReconnectTest.calls === 1)
        return { connected: false, authenticated: false, models: [] }
      return original(event)
    })
  })
  try {
    await page.reload()
    const usage = page.getByRole('region', { name: 'Codex 사용량 한도', exact: true })
    await usage.getByText('연결 후 한도를 확인할 수 있습니다.', { exact: true }).waitFor()
    await usage.getByRole('button', { name: '사용량 새로고침', exact: true }).click()
    await usage.getByRole('progressbar', { name: '1주 남은 사용량', exact: true }).waitFor()
    assert.equal(await app.evaluate(() => globalThis.usageReconnectTest.calls), 2)
  } finally {
    await app.evaluate(({ ipcMain }) => {
      ipcMain.removeHandler('codex:status')
      ipcMain.handle('codex:status', globalThis.usageReconnectTest.original)
      delete globalThis.usageReconnectTest
    })
  }
  console.log('사용량 재연결 검증 통과: 연결 확인 실패 후 사용량 새로고침으로 재연결하고 주간 한도를 표시합니다.')
}

async function checkNewTaskModelRefresh() {
  const modelId = 'gpt-6.3-astra'
  const originalDefaults = await page.evaluate(async (path) => {
    const settings = await window.desktop.getSettings()
    const key = window.desktop.platform === 'win32' ? path.toLowerCase() : path
    return settings.projects[key]
  }, project)
  const reconnect = page.getByRole('button', { name: 'Codex 연결 새로고침', exact: true })
  await until(() => reconnect.isEnabled(), '초기 Codex 모델 조회 완료')
  await app.evaluate(({ ipcMain }, id) => {
    const original = ipcMain._invokeHandlers.get('codex:status')
    let finish
    const pending = new Promise((resolve) => { finish = resolve })
    globalThis.modelRefreshTest = { original, finish }
    ipcMain.removeHandler('codex:status')
    ipcMain.handle('codex:status', async (event) => {
      await pending
      const status = await original(event)
      return { ...status, models: [...status.models, { id, name: 'GPT-6.3 Astra', efforts: ['high'], defaultEffort: 'high' }] }
    })
  }, modelId)
  const dialog = page.getByRole('dialog', { name: '새 작업', exact: true })
  try {
    await page.evaluate(({ path, model }) => window.desktop.updateProjectSettings(path, { baseRef: 'HEAD', model, effort: 'high' }), { path: project, model: modelId })
    await openTaskCreation()
    const model = dialog.getByRole('combobox', { name: '메인 에이전트 모델', exact: true })
    const option = model.locator(`option[value="${modelId}"]`)
    await dialog.getByRole('status').filter({ hasText: 'Codex 모델 목록을 확인하고 있습니다.' }).waitFor()
    assert.match(await option.innerText(), /확인 중/)
    await app.evaluate(() => globalThis.modelRefreshTest.finish())
    await until(async () => await option.innerText() === 'GPT-6.3 Astra', '새 Codex 모델 반영')
    assert.equal(await model.inputValue(), modelId)
    assert.equal(await dialog.getByRole('combobox', { name: '메인 에이전트 추론 수준', exact: true }).inputValue(), 'high')
    await until(() => dialog.getByRole('button', { name: '만들기', exact: true }).isEnabled(), '갱신된 모델로 작업 생성 가능')
  } finally {
    await app.evaluate(({ ipcMain }) => {
      const { finish, original } = globalThis.modelRefreshTest
      finish()
      ipcMain.removeHandler('codex:status')
      ipcMain.handle('codex:status', original)
      delete globalThis.modelRefreshTest
    })
    if (await dialog.isVisible()) await dialog.getByRole('button', { name: '취소', exact: true }).click()
    await page.evaluate(({ path, defaults }) => defaults
      ? window.desktop.updateProjectSettings(path, defaults)
      : window.desktop.resetProjectSettings(path), { path: project, defaults: originalDefaults })
  }
  console.log('모델 목록 갱신 검증 통과: 새 작업을 열면 목록을 다시 확인하고 새 모델과 저장된 추론 수준을 적용합니다.')
}

async function checkQuestionDraft(first, second) {
  await app.evaluate(({ BrowserWindow }, workspace) => {
    BrowserWindow.getAllWindows()[0].webContents.send('codex:session', {
      id: 'ui-session', workspace, title: '관찰 세션', status: 'waiting',
      messages: [{ id: 'message', kind: 'assistant', text: '실제 세션 본문 표시' },
        { id: 'command', kind: 'command', text: '집계 명령 기록', detail: '명령 상세 출력' },
        { id: 'long-message', kind: 'assistant', text: Array.from({ length: 40 }, (_, index) => `스크롤 검증 문단 ${index}`).join('\n\n') }],
      requests: [{ id: 'draft-question', kind: 'questions', title: '답변 초안 검증',
        questions: [{ id: 'q', question: '초안 보존 질문' }] }], updatedAt: Date.now(), canAcceptDirectInput: false,
    })
  }, first.path)
  await tabGroup('메인').click()
  const tabs = page.getByRole('tablist', { name: '작업 탭' })
  await tabs.getByRole('tab', { name: /관찰 세션/ }).click()
  await page.getByLabel('초안 보존 질문').fill('탭을 이동해도 유지할 답변')
  await tabs.getByRole('tab', { name: new RegExp(first.name) }).click()
  await tabs.getByRole('tab', { name: /관찰 세션/ }).click()
  const conversation = page.locator('.session-tab-view:not([hidden]) .conversation')
  assert.equal(await conversation.getByLabel('초안 보존 질문').inputValue(), '탭을 이동해도 유지할 답변')
  await conversation.getByText('집계 명령 기록', { exact: true }).click()
  await conversation.evaluate(async (node) => {
    node.scrollTop = 60
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
  })
  await page.locator('.task-row').and(page.getByTitle(second.path, { exact: true })).click()
  await page.locator('.task-row').and(page.getByTitle(first.path, { exact: true })).click()
  assert.equal(await tabs.getByRole('tab', { name: /관찰 세션/ }).getAttribute('aria-selected'), 'true')
  assert.equal(await conversation.getByLabel('초안 보존 질문').inputValue(), '탭을 이동해도 유지할 답변')
  assert.equal(await conversation.evaluate((node) => node.scrollTop), 60)
  assert.equal(await conversation.locator('details[open]').count(), 1)
  await tabs.getByRole('tab', { name: new RegExp(first.name) }).click()
}

async function checkBrowserSettings(settings) {
  await settings.getByRole('tab', { name: '브라우저', exact: true }).click()
  const select = settings.getByRole('combobox', { name: 'Codex 브라우저', exact: true })
  await select.waitFor()
  assert.equal(await select.inputValue(), 'chrome')
  const before = await page.evaluate(() => window.desktop.getSettings())
  await select.selectOption('msedge')
  assert.deepEqual((await page.evaluate(() => window.desktop.getSettings())).browser, { browser: 'chrome' }, '선택만으로 저장하지 않습니다.')
  await settings.getByRole('button', { name: '브라우저 설정 저장', exact: true }).click()
  await settings.getByRole('status').filter({ hasText: '브라우저 설정을 저장했습니다.' }).waitFor()
  assert.deepEqual((await page.evaluate(() => window.desktop.getSettings())).browser, { browser: 'msedge' })
  await settings.getByRole('tab', { name: '프로그램 정보', exact: true }).click()
  await settings.getByRole('tab', { name: '브라우저', exact: true }).click()
  assert.equal(await select.inputValue(), 'msedge')
  await app.evaluate(({ ipcMain }) => {
    globalThis.browserCheckHandler = ipcMain._invokeHandlers.get('browser:check')
    ipcMain.removeHandler('browser:check')
    ipcMain.handle('browser:check', () => ({ ok: false, message: '테스트: 선택한 브라우저가 설치되어 있지 않습니다.' }))
  })
  try {
    await settings.getByRole('button', { name: '브라우저 연결 확인', exact: true }).click()
    await settings.getByRole('alert').filter({ hasText: '선택한 브라우저가 설치되어 있지 않습니다.' }).waitFor()
    assert.equal(await select.inputValue(), 'msedge')
  } finally {
    await app.evaluate(({ ipcMain }) => {
      ipcMain.removeHandler('browser:check')
      ipcMain.handle('browser:check', globalThis.browserCheckHandler)
      delete globalThis.browserCheckHandler
    })
  }
  await select.selectOption('disabled')
  await settings.getByRole('button', { name: '브라우저 설정 저장', exact: true }).click()
  await settings.getByRole('status').filter({ hasText: '브라우저 설정을 저장했습니다.' }).waitFor()
  assert.equal(await settings.getByRole('button', { name: '브라우저 연결 확인', exact: true }).isDisabled(), true)
  await select.selectOption('chrome')
  await settings.getByRole('button', { name: '브라우저 설정 저장', exact: true }).click()
  await settings.getByRole('status').filter({ hasText: '브라우저 설정을 저장했습니다.' }).waitFor()
  const after = await page.evaluate(() => window.desktop.getSettings())
  assert.deepEqual(after.browser, { browser: 'chrome' })
  assert.deepEqual(after.notifications, before.notifications)
  assert.deepEqual(after.projects, before.projects)
  await page.screenshot({ path: 'artifacts/browser-settings.png' })
  await settings.getByRole('tab', { name: '일반', exact: true }).click()
  console.log('브라우저 설정 검증 통과: Chrome 기본값, Edge·사용 안 함 저장, 재조회, 연결 실패 표시와 기존 설정 보존.')
}
