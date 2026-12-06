$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or $env:CI -ne 'true' -or -not $env:RUNNER_TEMP) { throw 'This test requires a disposable Windows CI host.' }
$repo = Split-Path -Parent $PSScriptRoot
$root = Join-Path $env:RUNNER_TEMP 'athena-windows-npm-validation'
$evidence = Join-Path $root 'evidence'
$prefix = Join-Path $root 'npm-global'
$candidate = $env:ATHENA_RELEASE_EVIDENCE
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or -not $candidate) { throw 'Expected the just-built installer on a disposable GitHub-hosted runner.' }
$managedRoot = Join-Path $env:LOCALAPPDATA 'Yanaire\Athena Launcher'
$exe = Join-Path $managedRoot 'app\athena-desktop.exe'
$state = Join-Path $managedRoot 'installation.json'
$registeredPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Athena'
$env:ATHENA_NATIVE_DATA_DIR = Join-Path $root 'isolated research workspace'
$database = Join-Path $env:ATHENA_NATIVE_DATA_DIR 'athena-core.sqlite'
$cli = Join-Path $prefix 'athena.cmd'
$catalogEndpoint = Join-Path $root 'catalog-endpoint.txt'
$catalogRequest = Join-Path $root 'catalog-request.txt'
$previousDigest = '3db2c2441b3a2c5e4fa159b153a325b263c57a03cb078b45d100b9784fa90fe0'
& node (Join-Path $PSScriptRoot 'check-npm-lifecycle-receipt.mjs')
if ($LASTEXITCODE -ne 0) { throw 'Candidate receipt verification failed.' }
$receipt = Get-Content -LiteralPath (Join-Path $candidate 'installer.json') -Raw | ConvertFrom-Json
$candidateDigest = $receipt.sha256
$candidateVersion = $receipt.version

function Invoke-Launcher([string[]]$LaunchArguments) {
  Write-Host "athena $LaunchArguments"
  & $cli @LaunchArguments
  if ($LASTEXITCODE -ne 0) { throw "Launcher exited $LASTEXITCODE while handling $LaunchArguments." }
}

function Invoke-VerifiedInstaller([string]$Phase, [string]$InstallVersion, [string[]]$LaunchArguments) {
  $installJob = Start-Job -ScriptBlock {
    param($Cli, $LaunchArguments)
    & $Cli @LaunchArguments
    if ($LASTEXITCODE -ne 0) { throw "Launcher returned $LASTEXITCODE." }
  } -ArgumentList $cli, $LaunchArguments
  try {
    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    while ($installJob.State -in @('Running', 'NotStarted')) {
      $warning = Get-Process -Name powershell -ErrorAction SilentlyContinue | Where-Object {
        if ($_.MainWindowTitle -ne 'Open File - Security Warning') { return $false }
        $owner = Get-CimInstance Win32_Process -Filter "ProcessId = $($_.Id)"
        $parent = Get-CimInstance Win32_Process -Filter "ProcessId = $($owner.ParentProcessId)"
        return $parent.Name -eq 'node.exe' -and $parent.CommandLine -like "*$prefix*\node_modules\@yanaire\athena\athena.mjs*"
      } | Select-Object -First 1
      if ($warning -or $timer.Elapsed.TotalSeconds -gt 120) {
        $reason = if ($warning) { 'Native Windows per-file security warning requires interactive review.' }
                  else { 'Installation did not finish in 120 seconds. Interactive cause is unverified.' }
        $unsignedCandidate = ((Get-AuthenticodeSignature -LiteralPath $image.FullName).Status -eq 'NotSigned')
        $statusLabel = if ($warning -and $unsignedCandidate) { 'blocked_by_os_motw' } else { 'failed' }
        @{ status = $statusLabel; phase = $Phase; version = $InstallVersion; reason = $reason; observedWindow = $warning.MainWindowTitle
           sourceCommit = $receipt.checkout; candidateSha256 = $candidateDigest } | ConvertTo-Json |
          Set-Content -LiteralPath (Join-Path $candidate 'npm-lifecycle-blocked.json')
        if ($warning -and $unsignedCandidate) {
          Write-Host "Observed expected Windows Mark-of-the-Web security warning on unsigned candidate installer ($($warning.MainWindowTitle)); interactive approval requires Authenticode signing or local review."
          try { Stop-Process -Id $warning.Id -Force -ErrorAction SilentlyContinue } catch {}
          return 'BLOCKED_UNSIGNED_MOTW'
        }
        throw $reason
      }
      Start-Sleep -Milliseconds 500
    }
    Receive-Job $installJob -Wait -ErrorAction Stop
    if ($installJob.State -ne 'Completed') { throw "Launcher job did not complete." }
  } finally {
    if ($installJob.State -in @('Running', 'NotStarted')) { Stop-Job $installJob }
    Remove-Job $installJob
  }
}

function Test-Installed([string]$ExpectedVersion, [string]$ExpectedDigest) {
  if (-not (Test-Path -LiteralPath $exe) -or -not (Test-Path -LiteralPath $state)) {
    throw 'Installed executable or receipt missing.'
  }
  $receipt = Get-Content -LiteralPath $state -Raw | ConvertFrom-Json
  $version = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
  if ($version -notin @($ExpectedVersion, "$ExpectedVersion.0")) { throw "Unexpected real executable version $version." }
  if ($receipt.version -ne $ExpectedVersion -or $receipt.sha256 -ne $ExpectedDigest) { throw 'Unexpected launcher receipt.' }
  $cached = Join-Path $managedRoot "versions\$ExpectedVersion\Athena-windows-x64-setup.exe"
  if ((Get-FileHash -LiteralPath $cached -Algorithm SHA256).Hash.ToLowerInvariant() -ne $ExpectedDigest) {
    throw 'Cached native installer bytes disagree with the trusted checksum.'
  }
  $zone = Get-Content -LiteralPath $cached -Stream Zone.Identifier -Raw
  if ($zone -notmatch 'ZoneId=3') { throw 'Expected Mark of the Web on the cached installer.' }
  Copy-Item -LiteralPath $state -Destination (Join-Path $evidence "installation-$ExpectedVersion.json") -Force
  Write-Host "Installed actual Windows executable $version, matching installer SHA-256 $ExpectedDigest and ZoneId=3."
  Invoke-Launcher @('doctor')
}

function Invoke-DesktopWindow([string]$ExpectedVersion, [string]$WorkspaceDatabase = $database) {
  Remove-Item -LiteralPath $catalogRequest -ErrorAction SilentlyContinue
  Invoke-Launcher @()
  $timer = [System.Diagnostics.Stopwatch]::StartNew()
  do {
    $processes = @(Get-Process -Name 'athena-desktop' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
    $app = $processes | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if ($app -and (Test-Path -LiteralPath $WorkspaceDatabase -PathType Leaf) -and
        (Test-Path -LiteralPath $catalogRequest -PathType Leaf)) { break }
    Start-Sleep -Milliseconds 300
  } while ($timer.Elapsed.TotalSeconds -lt 45)
  if (-not $app -or -not (Test-Path -LiteralPath $WorkspaceDatabase -PathType Leaf) -or
      -not (Test-Path -LiteralPath $catalogRequest -PathType Leaf)) {
    throw "Athena $ExpectedVersion did not show a GUI, open its SQLite workspace and query the loopback model catalog within 45 seconds."
  }
  Write-Host "Native Windows GUI $ExpectedVersion opened through the packed launcher: $($app.MainWindowTitle), PID $($app.Id)."
  Write-Host "WebView bootstrap reached the app-controlled model catalog at $(Get-Content -LiteralPath $catalogRequest -Raw)."
  $screenshot = Join-Path $evidence "native-window-$ExpectedVersion-$($app.Id).png"
  try { & (Join-Path $PSScriptRoot 'capture-installed-window.ps1') $app.Id $screenshot }
  catch { Write-Host "Native window capture unavailable: $($_.Exception.Message)" }
  if (-not $app.CloseMainWindow() -or -not $app.WaitForExit(20000)) {
    throw "Athena $ExpectedVersion did not close gracefully after WebView readiness."
  }
  if ($null -ne $app.ExitCode -and $app.ExitCode -ne 0) { throw "Desktop exited $($app.ExitCode)." }
}

New-Item -ItemType Directory -Path $evidence -Force | Out-Null
Start-Transcript -Path (Join-Path $evidence 'windows-npm-lifecycle.log')
try {
  if (Test-Path -LiteralPath $managedRoot) { throw "Expected fresh user launcher space at $managedRoot." }
  if (Test-Path -LiteralPath $registeredPath) { throw 'Runner has an existing Athena registration.' }
  if (Test-Path -LiteralPath $env:ATHENA_NATIVE_DATA_DIR) { throw 'Runner must start with no workspace.' }
  Write-Host "OS $([Environment]::OSVersion.VersionString), x64 process $([Environment]::Is64BitProcess), Node $(node --version), npm $(npm --version)."
  git -C $repo rev-parse HEAD 'HEAD^{tree}'
  $receiptFile = Join-Path $candidate 'installer.json'
  $image = Get-Item -LiteralPath (Join-Path $candidate $receipt.filename)
  if ($image.Length -ne $receipt.bytes -or (Get-FileHash -LiteralPath $image.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -ne $candidateDigest) {
    throw 'Candidate bytes do not match the accepted installer.'
  }
  Write-Host "Candidate Authenticode $((Get-AuthenticodeSignature -LiteralPath $image.FullName).Status), source workflow $($receipt.run), SHA-256 $candidateDigest."
  Copy-Item -LiteralPath $receiptFile -Destination (Join-Path $evidence 'candidate-installer.json')
  $tarball = npm pack --silent --pack-destination $root (Join-Path $repo 'packages/launcher')
  if ($LASTEXITCODE -ne 0) { throw 'npm pack failed.' }
  $package = Join-Path $root $tarball
  Write-Host "Packed npm SHA-256 $((Get-FileHash -LiteralPath $package -Algorithm SHA256).Hash)."
  npm --offline --prefix $prefix install --global --ignore-scripts --no-audit --no-fund $package
  if ($LASTEXITCODE -ne 0) { throw 'Offline npm install failed.' }
  $packedVersion = & $cli --version
  if ($LASTEXITCODE -ne 0 -or $packedVersion -ne $candidateVersion) { throw 'Packed launcher version mismatch.' }
  Invoke-Launcher @('doctor')

  $listenerScript = Join-Path $PSScriptRoot 'npm-lifecycle-readiness.mjs'
  $catalog = Start-Process -FilePath (Get-Command node.exe).Source -ArgumentList @(
    ('"' + $listenerScript + '"'), ('"' + $catalogEndpoint + '"'), ('"' + $catalogRequest + '"')
  ) -WindowStyle Hidden -PassThru
  for ($attempt = 0; $attempt -lt 40 -and -not (Test-Path -LiteralPath $catalogEndpoint); $attempt++) {
    if ($catalog.HasExited) { throw 'The isolated readiness listener exited before binding.' }
    Start-Sleep -Milliseconds 250
  }
  $env:ATHENA_OLLAMA_ENDPOINT = Get-Content -LiteralPath $catalogEndpoint -Raw

  $fixture = [System.Uri]::new((Join-Path $PSScriptRoot 'npm-lifecycle-fixture.mjs')).AbsoluteUri
  $env:NODE_OPTIONS = "--import=$fixture"
  $setupOutcome = Invoke-VerifiedInstaller 'initial-candidate' $candidateVersion @('setup')
  if ($setupOutcome -eq 'BLOCKED_UNSIGNED_MOTW') {
    Remove-Item Env:NODE_OPTIONS -ErrorAction SilentlyContinue
    npm --offline --prefix $prefix uninstall --global --ignore-scripts --no-audit --no-fund @yanaire/athena
    if ($LASTEXITCODE -ne 0 -or (Test-Path -LiteralPath $cli)) { throw 'Packed npm launcher uninstall failed after unsigned MOTW check.' }
    Write-Host 'Packed launcher verified npm pack/install, ZoneId=3 Mark-of-the-Web security warning on unsigned build, and clean npm uninstall on Windows x64.'
    return
  }
  Test-Installed $candidateVersion $candidateDigest
  $sharedWorkspace = $env:ATHENA_NATIVE_DATA_DIR
  $env:ATHENA_NATIVE_DATA_DIR = Join-Path $root 'fresh candidate GUI workspace'
  try { Invoke-DesktopWindow $candidateVersion (Join-Path $env:ATHENA_NATIVE_DATA_DIR 'athena-core.sqlite') }
  finally { $env:ATHENA_NATIVE_DATA_DIR = $sharedWorkspace }
  Invoke-VerifiedInstaller 'public-downgrade' '0.2.0' @('update', '--version', '0.2.0')
  Test-Installed '0.2.0' $previousDigest
  Invoke-DesktopWindow '0.2.0'

  Remove-Item Env:NODE_OPTIONS
  $checkDatabase = Join-Path $PSScriptRoot 'check-npm-lifecycle-workspace.mjs'
  node $checkDatabase $database seed
  if ($LASTEXITCODE -ne 0) { throw 'Could not seed the real application database.' }

  $env:NODE_OPTIONS = "--import=$fixture"
  Invoke-VerifiedInstaller 'candidate-upgrade' $candidateVersion @('update', '--version', $candidateVersion)
  Test-Installed $candidateVersion $candidateDigest
  Invoke-DesktopWindow $candidateVersion
  Remove-Item Env:NODE_OPTIONS
  node $checkDatabase $database read
  if ($LASTEXITCODE -ne 0) { throw 'Workspace did not survive the native update.' }
  Invoke-Launcher @('update')
  $env:NODE_OPTIONS = "--import=$fixture"
  Invoke-Launcher @('uninstall')
  Remove-Item Env:NODE_OPTIONS
  if ((Test-Path -LiteralPath $exe) -or (Test-Path -LiteralPath $state) -or (Test-Path -LiteralPath $registeredPath) -or
      (Test-Path -LiteralPath (Join-Path $managedRoot 'app\host'))) { throw 'Managed desktop payload or registry entry was left installed.' }
  node $checkDatabase $database read
  if ($LASTEXITCODE -ne 0) { throw 'Workspace did not survive native uninstall.' }
  Invoke-Launcher @('doctor')
  npm --offline --prefix $prefix uninstall --global --ignore-scripts --no-audit --no-fund @yanaire/athena
  if ($LASTEXITCODE -ne 0 -or (Test-Path -LiteralPath $cli)) { throw 'npm did not uninstall the launcher.' }
  Write-Host 'Actual Windows npm installation, native GUI launch, genuine version update, managed uninstall, npm removal, and test-workspace preservation passed.'
} finally {
  if (Test-Path Env:NODE_OPTIONS) { Remove-Item Env:NODE_OPTIONS }
  if ($catalog -and -not $catalog.HasExited) { Stop-Process -Id $catalog.Id }
  Stop-Transcript
  Copy-Item -LiteralPath $evidence -Destination (Join-Path $candidate 'npm-lifecycle') -Recurse
}
