import { spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { once } from 'node:events'
import type { IncomingMessage } from 'node:http'
import type { AddressInfo } from 'node:net'
import { WebSocket, WebSocketServer } from 'ws'
import { connectCodexProxy } from './codex-client.ts'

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

export async function openCodexTerminalProxy(binary: string, attachment: AttachmentServerConfig) {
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

    terminal.pause()
    terminal.on('message', (data) => {
      const send = () => codex.send(configureTerminalAttachments(data.toString(), attachment))
      if (codex.readyState === WebSocket.OPEN) send()
      else if (codex.readyState === WebSocket.CONNECTING) codex.once('open', send)
    })
    codex.on('message', (data, binary) => {
      if (terminal.readyState === WebSocket.OPEN) terminal.send(data, { binary })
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
