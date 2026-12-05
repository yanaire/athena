$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or $env:CI -ne 'true' -or -not $env:RUNNER_TEMP) { throw 'This test requires a disposable Windows CI host.' }
$repo = Split-Path -Parent $PSScriptRoot
$root = Join-Path $env:RUNNER_TEMP 'athena-windows-npm-validation'
$evidence = Join-Path $root 'evidence'
$prefix = Join-Path $root 'npm-global'
$candidate = Join-Path $env:RUNNER_TEMP 'candidate-installer'
$managedRoot = Join-Path $env:LOCALAPPDATA 'Yanaire\Athena Launcher'
$exe = Join-Path $managedRoot 'app\athena-desktop.exe'
$state = Join-Path $managedRoot 'installation.json'
$registeredPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Athena'
$env:ATHENA_NATIVE_DATA_DIR = Join-Path $root 'isolated research workspace'
$database = Join-Path $env:ATHENA_NATIVE_DATA_DIR 'athena-core.sqlite'
$cli = Join-Path $prefix 'athena.cmd'
$planFile = Join-Path $root 'approval-plan.json'
$catalogEndpoint = Join-Path $root 'catalog-endpoint.txt'
$catalogRequest = Join-Path $root 'catalog-request.txt'
$previousDigest = '3db2c2441b3a2c5e4fa159b153a325b263c57a03cb078b45d100b9784fa90fe0'
$candidateDigest = '68a95cd2f1573c19919e624fdeef7aeebf2959337c4045b3899911c13aa88854'

function Invoke-Launcher([string[]]$LaunchArguments) {
  Write-Host "athena $LaunchArguments"
  & $cli @LaunchArguments
  if ($LASTEXITCODE -ne 0) { throw "Launcher exited $LASTEXITCODE while handling $LaunchArguments." }
}

function Invoke-VerifiedInstaller([string]$Phase, [string]$InstallVersion, [string[]]$LaunchArguments) {
  @{ phase = $Phase; version = $InstallVersion } | ConvertTo-Json -Compress | Set-Content -LiteralPath $planFile -Encoding utf8
  try { Invoke-Launcher $LaunchArguments }
  finally { Remove-Item -LiteralPath $planFile -ErrorAction SilentlyContinue }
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
$watch = Start-Job -FilePath (Join-Path $PSScriptRoot 'observe-windows-nsis.ps1') -ArgumentList $managedRoot, $evidence
Start-Transcript -Path (Join-Path $evidence 'windows-npm-lifecycle.log')
try {
  if (Test-Path -LiteralPath $managedRoot) { throw "Expected fresh user launcher space at $managedRoot." }
  if (Test-Path -LiteralPath $registeredPath) { throw 'Runner has an existing Athena registration.' }
  if (Test-Path -LiteralPath $env:ATHENA_NATIVE_DATA_DIR) { throw 'Runner must start with no workspace.' }
  Write-Host "OS $([Environment]::OSVersion.VersionString), x64 process $([Environment]::Is64BitProcess), Node $(node --version), npm $(npm --version)."
  git -C $repo rev-parse HEAD 'HEAD^{tree}'
  $receiptFile = Join-Path $candidate 'installer.json'
  $receipt = Get-Content -LiteralPath $receiptFile -Raw | ConvertFrom-Json
  if ($receipt.checkout -ne 'cd1211fbcd1da8a6afec56e784842da6b91a8016' -or $receipt.tree -ne 'cdeb3ee37dae84a07eb1cf6f88a96424b702d10f' -or
      $receipt.run -ne '47486030771' -or $receipt.attempt -ne '1' -or $receipt.version -ne '0.3.0' -or $receipt.target -ne 'x86_64-pc-windows-msvc' -or
      $receipt.sha256 -ne $candidateDigest -or $receipt.filename -ne 'Athena_0.3.0_x64-setup.exe') { throw 'Unexpected accepted-installer receipt.' }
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
  Invoke-Launcher @('--version')
  Invoke-Launcher @('doctor')

  $listenerScript = Join-Path $PSScriptRoot 'validate-windows-npm-readiness.mjs'
  $catalog = Start-Process -FilePath (Get-Command node.exe).Source -ArgumentList @(
    ('"' + $listenerScript + '"'), ('"' + $catalogEndpoint + '"'), ('"' + $catalogRequest + '"')
  ) -WindowStyle Hidden -PassThru
  for ($attempt = 0; $attempt -lt 40 -and -not (Test-Path -LiteralPath $catalogEndpoint); $attempt++) {
    if ($catalog.HasExited) { throw 'The isolated readiness listener exited before binding.' }
    Start-Sleep -Milliseconds 250
  }
  $env:ATHENA_OLLAMA_ENDPOINT = Get-Content -LiteralPath $catalogEndpoint -Raw

  $env:ATHENA_APPROVAL_PLAN = $planFile
  $env:ATHENA_APPROVAL_PREFIX = $prefix
  $env:ATHENA_APPROVAL_EVIDENCE = $evidence
  $env:ATHENA_APPROVAL_ROOT = $managedRoot
  $approvalScript = Join-Path $PSScriptRoot 'accept-verified-windows-installer.ps1'
  $approver = Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe') `
    -ArgumentList @('-NoProfile', '-NonInteractive', '-File', ('"' + $approvalScript + '"')) `
    -RedirectStandardOutput (Join-Path $evidence 'installer-approval.stdout.log') `
    -RedirectStandardError (Join-Path $evidence 'installer-approval.stderr.log') -WindowStyle Hidden -PassThru

  $env:ATHENA_VALIDATION_CANDIDATE = $candidate
  $fixture = [System.Uri]::new((Join-Path $PSScriptRoot 'validate-windows-npm-release-fixture.mjs')).AbsoluteUri
  $env:NODE_OPTIONS = "--import=$fixture"
  Invoke-VerifiedInstaller 'initial-candidate' '0.3.0' @('setup')
  Test-Installed '0.3.0' $candidateDigest
  $sharedWorkspace = $env:ATHENA_NATIVE_DATA_DIR
  $env:ATHENA_NATIVE_DATA_DIR = Join-Path $root 'fresh candidate GUI workspace'
  try { Invoke-DesktopWindow '0.3.0' (Join-Path $env:ATHENA_NATIVE_DATA_DIR 'athena-core.sqlite') }
  finally { $env:ATHENA_NATIVE_DATA_DIR = $sharedWorkspace }
  Invoke-VerifiedInstaller 'public-downgrade' '0.2.0' @('update', '--version', '0.2.0')
  Test-Installed '0.2.0' $previousDigest
  Invoke-DesktopWindow '0.2.0'

  Remove-Item Env:NODE_OPTIONS
  $checkDatabase = Join-Path $root 'verify-research-data.mjs'
  @'
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
const [file, mode] = process.argv.slice(2);
const db = new DatabaseSync(file);
try {
  assert.equal(db.prepare('PRAGMA quick_check').get().quick_check, 'ok');
  assert.ok(db.prepare("SELECT 1 AS present FROM sqlite_schema WHERE type='table' AND name='desktop_projects'").get().present);
  if (mode === 'write') {
    db.exec("CREATE TABLE npm_lifecycle_validation (value TEXT NOT NULL)");
    db.prepare("INSERT INTO npm_lifecycle_validation(value) VALUES (?)").run('synthetic-research-workspace-sentinel');
  }
  assert.equal(db.prepare("SELECT value FROM npm_lifecycle_validation").get().value, 'synthetic-research-workspace-sentinel');
  console.log('SQLite quick_check passed and the synthetic sentinel is present in the native Athena workspace.');
} finally { db.close(); }
'@ | Set-Content -LiteralPath $checkDatabase -Encoding utf8
  node $checkDatabase $database write
  if ($LASTEXITCODE -ne 0) { throw 'Could not seed the real application database.' }

  $env:NODE_OPTIONS = "--import=$fixture"
  Invoke-VerifiedInstaller 'candidate-upgrade' '0.3.0' @('update', '--version', '0.3.0')
  Test-Installed '0.3.0' $candidateDigest
  Invoke-DesktopWindow '0.3.0'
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
  if ($approver -and -not $approver.HasExited) { Stop-Process -Id $approver.Id }
  if ($catalog -and -not $catalog.HasExited) { Stop-Process -Id $catalog.Id }
  if ($watch) { Stop-Job $watch; Receive-Job $watch -ErrorAction Continue; Remove-Job $watch }
  Stop-Transcript
}
