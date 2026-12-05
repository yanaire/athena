param([Parameter(Mandatory)][string]$ManagedRoot, [Parameter(Mandatory)][string]$Evidence)
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true' -or -not $IsWindows) { throw 'The installer observer is limited to the disposable Windows runner.' }
$observations = Join-Path $Evidence 'installer-observations.jsonl'
$wall = [System.Diagnostics.Stopwatch]::StartNew()
$screenshotAvailable = $false
try {
  Add-Type -AssemblyName System.Windows.Forms
  $screenshotAvailable = $true
} catch {
  @{ screenshotError = $_.Exception.Message } | ConvertTo-Json -Compress | Add-Content $observations
}
$samples = 0
while ($wall.Elapsed.TotalSeconds -lt 150) {
  $ledger = @{
    elapsedSeconds = [Math]::Round($wall.Elapsed.TotalSeconds, 1)
    hasLock = Test-Path -LiteralPath (Join-Path $ManagedRoot 'operation.lock')
    hasReceipt = Test-Path -LiteralPath (Join-Path $ManagedRoot 'installation.json')
    hasInstalledDesktop = Test-Path -LiteralPath (Join-Path $ManagedRoot 'app\athena-desktop.exe')
    hasRegistration = Test-Path -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Athena'
  }
  try {
    $ledger.processes = @(Get-CimInstance Win32_Process | Where-Object {
      $_.Name -match 'athena|smartscreen|consent|explorer|powershell|node\.exe|cmd\.exe|setup\.exe|nsis|msiexec|rundll32'
    } | Select-Object ProcessId, ParentProcessId, Name, ExecutablePath, SessionId)
    $ledger.windows = @(Get-Process | Where-Object { $_.MainWindowHandle -ne 0 } |
      Select-Object Id, SessionId, ProcessName, MainWindowTitle)
    $cached = Join-Path $ManagedRoot 'versions\0.3.0\Athena-windows-x64-setup.exe'
    if (Test-Path -LiteralPath $cached) {
      $ledger.cachedSignature = [string](Get-AuthenticodeSignature -LiteralPath $cached).Status
      $ledger.cachedZone = Get-Content -LiteralPath $cached -Stream Zone.Identifier -Raw -ErrorAction SilentlyContinue
    }
  } catch {
    $ledger.observerError = $_.Exception.Message
  }
  $ledger | ConvertTo-Json -Depth 5 -Compress | Add-Content $observations
  if ($screenshotAvailable -and $ledger.hasLock -and -not $ledger.hasReceipt -and $samples -lt 5) {
    try {
      $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
      $bitmap = [System.Drawing.Bitmap]::new($bounds.Width, $bounds.Height)
      $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
      try {
        $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
        $bitmap.Save((Join-Path $Evidence "installer-desktop-$samples.png"), [System.Drawing.Imaging.ImageFormat]::Png)
      } finally {
        $graphics.Dispose()
        $bitmap.Dispose()
      }
    } catch {
      @{ elapsedSeconds = [Math]::Round($wall.Elapsed.TotalSeconds, 1); screenshotError = $_.Exception.Message } |
        ConvertTo-Json -Compress | Add-Content $observations
    }
    $samples += 1
  }
  Start-Sleep -Seconds 12
}
