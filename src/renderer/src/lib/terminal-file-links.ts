import type { ILink, ILinkProvider, Terminal } from '@xterm/xterm'
import { isTerminalDocument, terminalFilePath } from '../../../shared/terminal-file-links'

const pathTokens = /\(((?:[^()]|\([^()]*\))+)\)|`([^`]+)`|"([^"\r\n]+)"|'([^'\r\n]+)'|<([^<>]+)>|[^\s`"'<>()[\]{}]+/gu

function filePath(text: string) {
  if (/^file:\/\//i.test(text)) return text
  if (/^[a-z][\w+.-]*:/i.test(text) && !/^[a-z]:[/\\]/i.test(text)) return undefined
  return isTerminalDocument(terminalFilePath(text)) ? text : undefined
}

export function terminalFileLinks(term: Terminal, activate: ILink['activate']): ILinkProvider {
  return {
    provideLinks(y, callback) {
      const buffer = term.buffer.active
      const rowLimit = Math.ceil(4096 / term.cols)
      let startRow = y - 1
      while (startRow > 0 && y - startRow < rowLimit && buffer.getLine(startRow)?.isWrapped) startRow--
      const positions: { x: number; y: number; end: number }[] = []
      const cell = buffer.getNullCell()
      let text = ''
      for (let row = startRow; row < startRow + rowLimit; row++) {
        const line = buffer.getLine(row)
        if (!line || (row > startRow && !line.isWrapped)) break
        for (let column = 0; column < line.length; column++) {
          const width = line.getCell(column, cell)?.getWidth()
          if (!width) continue
          const chars = cell.getChars() || ' '
          text += chars
          const position = { x: column + 1, y: row + 1, end: column + width }
          for (let index = 0; index < chars.length; index++) positions.push(position)
        }
      }
      const links: ILink[] = []
      for (const match of text.matchAll(pathTokens)) {
        const delimited = match.slice(1).find((value) => value !== undefined)
        const candidate = delimited ?? match[0].replace(/[.,;!?]+$/, '')
        const path = filePath(candidate)
        if (!path) continue
        const offset = match.index + (delimited ? 1 : 0)
        const start = positions[offset]
        const end = positions[offset + candidate.length - 1]
        if (start.y <= y && y <= end.y)
          links.push({ text: path, range: { start: { x: start.x, y: start.y }, end: { x: end.end, y: end.y } }, activate })
      }
      callback(links)
    },
  }
}
