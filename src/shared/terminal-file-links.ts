const fileExtensions = /\.(?:avif|bmp|gif|heic|heif|ico|jpe?g|png|svg|tiff?|webp|pdf|docx?|odt|pages|rtf|txt|md|markdown|html?|csv|tsv|xlsx?|ods|numbers|pptx?|odp|key|json|xml|ya?ml|log|m4a|mp3|ogg|wav|flac|aac|mov|mp4|m4v|mkv|webm|avi|zip|7z|tar|gz)$/i

export function terminalFilePath(value: string) {
  return value.replace(/(?::\d+(?::\d+)?(?:-\d+(?::\d+)?)?|#L\d+(?:C\d+)?(?:-L\d+(?:C\d+)?)?)$/i, '')
}

export function isTerminalDocument(path: string) {
  return fileExtensions.test(path)
}
