import { spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { once } from 'node:events'
import type { IncomingMessage } from 'node:http'
import type { AddressInfo } from 'node:net'
import { isAbsolute } from 'node:path'
import { WebSocket, WebSocketServer } from 'ws'
import { connectCodexProxy } from './codex-client.ts'
import { pathKey, registeredWorktreeRoot, workspaceContains } from './git.ts'

export const attachmentServerName = 'lite_ide_attachments'
const tokenEnv = 'LITE_IDE_CODEX_TERMINAL_TOKEN'

export type AttachmentServerConfig = {
  command: string
  args: string[]
  env: Record<string, string>
  enabled: boolean
}

export function configureTerminalAttachments(message: string, attachment: AttachmentServerConfig): string {
  let request: { method?: string; params?: { config?: Record<string, unknown> } } | null
  try { request = JSON.parse(message) } catch { return message }
  // 원격 TUI는 mcp_servers 실행 옵션을 전달하지 않아 대화를 여는 요청에 직접 설정합니다.
  if (!request?.params || typeof request.params !== 'object' || Array.isArray(request.params) ||
    (request.method !== 'thread/start' && request.method !== 'thread/resume')) return message
  request.params.config = { ...request.params.config, [`mcp_servers.${attachmentServerName}`]: attachment }
  return JSON.stringify(request)
}

export function inheritTerminalWorktreeTrust(message: string, workspace: string, root: string): string {
  const response = JSON.parse(message) as {
    result?: {
      config?: { projects?: Record<string, { trust_level?: string } | null> }
      layers?: { name?: { type?: string }; disabledReason?: string | null }[]
    }
  }
  const projects = response.result?.config?.projects
  if (!projects || Array.isArray(projects) || typeof projects !== 'object' ||
    response.result?.layers?.some((layer) => layer.name?.type === 'project' && layer.disabledReason)) return message

  const workspaceKey = pathKey(workspace)
  const rootKey = pathKey(root)
  const level = projects[root]?.trust_level ?? Object.entries(projects)
    .find(([path]) => isAbsolute(path) && pathKey(path) === rootKey)?.[1]?.trust_level
  if (level !== 'trusted') return message
  for (const [path, project] of Object.entries(projects)) {
    if (!isAbsolute(path)) continue
    if (pathKey(path) === workspaceKey ||
      (project?.trust_level === 'untrusted' && workspaceContains(path, workspace))) return message
  }

  // 원본 저장소에 이미 허용된 신뢰를 이 Worktree의 화면 조회에만 반영합니다.
  projects[workspace] = { trust_level: 'trusted' }
  return JSON.stringify(response)
}

export async function openCodexTerminalProxy(binary: string, attachment: AttachmentServerConfig, workspace?: string) {
  const root = workspace && await registeredWorktreeRoot(workspace).catch(() => undefined)
  const token = randomBytes(32).toString('base64url')
  const server = new WebSocketServer({
    host: '127.0.0.1',
    port: 0,
    verifyClient: ({ req }: { req: IncomingMessage }) => req.headers.authorization === `Bearer ${token}`,
  })
  server.on('connection', (terminal) => {
    const child = spawn(binary, ['app-server', 'proxy'], {
      stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true,
    })
    const codex = connectCodexProxy(child)
    let disconnected = false
    const disconnect = () => {
      if (disconnected) return
      disconnected = true
      terminal.terminate()
      codex.terminate()
      child.kill()
    }
    terminal.on('error', disconnect)
    terminal.once('close', disconnect)
    codex.on('error', disconnect)
    codex.once('close', disconnect)
    child.on('error', disconnect)
    child.stdin.on('error', disconnect)
    child.once('exit', disconnect)
    child.stderr.resume()

    const trustReads = new Set<string>()
    terminal.pause()
    terminal.on('message', (data) => {
      const message = data.toString()
      if (root && workspace) {
        try {
          const { id, method, params } = JSON.parse(message)
          if (method === 'config/read' && typeof id === 'string' && id.startsWith('tui-project-trust-read-') &&
            params?.includeLayers === true && typeof params.cwd === 'string' && isAbsolute(params.cwd) &&
            pathKey(params.cwd) === pathKey(workspace)) trustReads.add(id)
        } catch { /* 잘못된 요청은 Codex 서버가 처리합니다. */ }
      }
      const send = () => codex.send(configureTerminalAttachments(message, attachment))
      if (codex.readyState === WebSocket.OPEN) send()
      else if (codex.readyState === WebSocket.CONNECTING) codex.once('open', send)
    })
    codex.on('message', (data, binary) => {
      if (terminal.readyState !== WebSocket.OPEN) return
      if (root && workspace && trustReads.size && !binary) {
        try {
          const message = data.toString()
          if (trustReads.delete(JSON.parse(message)?.id)) {
            terminal.send(inheritTerminalWorktreeTrust(message, workspace, root))
            return
          }
        } catch { /* 응답이 예상 형식과 다르면 그대로 전달합니다. */ }
      }
      terminal.send(data, { binary })
    })
    codex.once('open', () => terminal.resume())
  })
  await once(server, 'listening')
  const { port } = server.address() as AddressInfo
  return {
    args: ['--remote', `ws://127.0.0.1:${port}`, '--remote-auth-token-env', tokenEnv],
    env: { [tokenEnv]: token },
    close() {
      server.close()
      for (const connection of server.clients) connection.terminate()
    },
  }
}
