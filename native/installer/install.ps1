param(
  [int]$AppProcessId, [string]$Installer, [string]$ExpectedHash,
  [string]$Ready, [string]$Failure, [string]$AppExecutable
)
$ErrorActionPreference = 'Stop'
$log = Join-Path (Split-Path -Parent $Ready) 'install.log'
function Write-InstallLog([string]$Message) {
  [System.IO.File]::AppendAllText($log, ([DateTime]::UtcNow.ToString('o') + ' ' + $Message + [Environment]::NewLine), (New-Object System.Text.UTF8Encoding($false)))
}
try {
  $parent = [System.Diagnostics.Process]::GetProcessById($AppProcessId)
  Write-InstallLog ('Waiting for app process ' + $AppProcessId)
  [System.IO.File]::WriteAllText($Ready, 'ready')
  $deadline = [DateTime]::UtcNow.AddSeconds(30)
  while (-not [System.IO.File]::Exists($Ready + '.go')) {
    if ([DateTime]::UtcNow -gt $deadline) { throw 'App did not authorize installation.' }
    [System.Threading.Thread]::Sleep(50)
  }
  if (-not $parent.WaitForExit(300000)) { throw 'App did not exit within five minutes.' }
  # Codex daemon이 소유한 앱 부속 MCP도 설치된 실행 파일을 사용합니다.
  # 명시한 스크립트를 첫 인수로 실행한 동일 앱의 도구만 정리합니다.
  $helperScripts = @('--attachment-mcp')
  $executablePattern = '(?:"' + [regex]::Escape($AppExecutable) + '"|' + [regex]::Escape($AppExecutable) + ')'
  $helperPatterns = @($helperScripts | ForEach-Object { '^' + $executablePattern + '\s+(?:"' + [regex]::Escape($_) + '"|' + [regex]::Escape($_) + ')(?=\s|$)' })
  # 메인 프로세스보다 늦게 종료되는 렌더러와 앱 런타임도 설치 파일을 잠글 수 있습니다.
  $deadline = [DateTime]::UtcNow.AddSeconds(30)
  $filter = "Name = '" + [System.IO.Path]::GetFileName($AppExecutable).Replace("'", "''") + "'"
  $lastPending = ''
  while ($true) {
    $pending = @(Get-CimInstance Win32_Process -Filter $filter | Where-Object { $_.ExecutablePath -eq $AppExecutable })
    if ($pending.Count -eq 0) { break }
    foreach ($candidate in $pending) {
      if (-not ($helperPatterns | Where-Object { $candidate.CommandLine -match $_ })) { continue }
      $current = Get-CimInstance Win32_Process -Filter ('ProcessId = ' + $candidate.ProcessId)
      if (-not $current -or $current.CreationDate -ne $candidate.CreationDate -or $current.ExecutablePath -ne $AppExecutable -or $current.CommandLine -ne $candidate.CommandLine) { continue }
      Write-InstallLog ('Stopping app helper process: ' + $candidate.ProcessId)
      $result = Invoke-CimMethod -InputObject $current -MethodName Terminate
      if ($result.ReturnValue -ne 0) { throw ('Could not stop app helper process: ' + $candidate.ProcessId) }
    }
    $ids = ($pending | ForEach-Object { [string]$_.ProcessId }) -join ', '
    if ($ids -ne $lastPending) { Write-InstallLog ('Waiting for remaining app processes: ' + $ids); $lastPending = $ids }
    if ([DateTime]::UtcNow -gt $deadline) { throw ('App processes are still running (PID: ' + $ids + '). Close all Lite IDE windows and retry the update.') }
    [System.Threading.Thread]::Sleep(200)
  }
  Write-InstallLog 'All app processes exited. Verifying installer checksum.'
  $algorithm = [System.Security.Cryptography.SHA256]::Create()
  $stream = [System.IO.File]::OpenRead($Installer)
  try { $actualHash = [System.BitConverter]::ToString($algorithm.ComputeHash($stream)).Replace('-', '') }
  finally { $stream.Dispose(); $algorithm.Dispose() }
  if ($actualHash -ne $ExpectedHash) {
    throw 'Installer checksum changed after download.'
  }
  $start = New-Object System.Diagnostics.ProcessStartInfo
  $start.FileName = $Installer
  $start.Arguments = '/S --force-run'
  $start.UseShellExecute = $false
  $start.WorkingDirectory = Split-Path -Parent $Installer
  $start.CreateNoWindow = $true
  $start.WindowStyle = [System.Diagnostics.ProcessWindowStyle]::Hidden
  Write-InstallLog 'Starting installer.'
  $setup = [System.Diagnostics.Process]::Start($start)
  $setup.WaitForExit()
  Write-InstallLog ('Installer exited with code ' + $setup.ExitCode)
  if ($setup.ExitCode -ne 0) { throw ('Installer exited with code ' + $setup.ExitCode) }
} catch {
  $message = $_.Exception.Message
  Write-InstallLog ('Failed: ' + $message)
  [System.IO.File]::WriteAllText($Failure, ($message + [Environment]::NewLine + 'Log: ' + $log), (New-Object System.Text.UTF8Encoding($false)))
  if ($parent -and $parent.HasExited -and [System.IO.File]::Exists($AppExecutable)) {
    $restart = New-Object System.Diagnostics.ProcessStartInfo
    $restart.FileName = $AppExecutable
    $restart.UseShellExecute = $false
    [System.Diagnostics.Process]::Start($restart) | Out-Null
  }
  exit 1
}
