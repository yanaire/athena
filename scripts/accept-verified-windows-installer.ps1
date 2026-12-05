# One-time approval through the real Windows dialog on the disposable test VM.
# Never change trust policy or toggle the Always ask checkbox.
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true' -or -not $env:RUNNER_TEMP -or -not $env:ATHENA_APPROVAL_PLAN) {
  throw 'Per-file approval is limited to this disposable validation runner.'
}
Import-Module -Name (Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class WindowsConsentClick
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Point { public int X; public int Y; }

    private delegate bool Enumerate(IntPtr window, IntPtr parameter);
    [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr parent, Enumerate callback, IntPtr parameter);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] private static extern IntPtr GetAncestor(IntPtr window, uint relation);
    [DllImport("user32.dll")] private static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] private static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] private static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] private static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
    [DllImport("user32.dll")] private static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, UIntPtr wParam,
        StringBuilder text, uint flags, uint timeout, out UIntPtr result);

    private static string ControlName(IntPtr window)
    {
        var label = new StringBuilder(128);
        UIntPtr copied;
        var ok = SendMessageTimeout(window, 0x000D, new UIntPtr(128), label, 2, 1000, out copied);
        return ok == IntPtr.Zero ? "" : label.ToString().Replace("&", "").Trim();
    }

    private static IntPtr VerifiedButton(IntPtr dialog, int x, int y, string name)
    {
        if (GetForegroundWindow() != dialog)
            SetForegroundWindow(dialog);
        if (GetForegroundWindow() != dialog)
            throw new InvalidOperationException("The exact installer warning is not in the foreground.");

        var button = WindowFromPoint(new Point { X = x, Y = y });
        if (button == IntPtr.Zero || GetAncestor(button, 2) != dialog || !IsWindowEnabled(button))
            throw new InvalidOperationException("The target point is not inside an enabled control of the exact warning.");

        if (!String.Equals(ControlName(button), name, StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("The native control text does not match " + name + ".");
        return button;
    }

    public static bool Checked(IntPtr dialog, string name)
    {
        var matches = new List<IntPtr>();
        EnumChildWindows(dialog, (window, parameter) =>
        {
            if (GetAncestor(window, 2) == dialog && String.Equals(ControlName(window), name, StringComparison.OrdinalIgnoreCase))
                matches.Add(window);
            return true;
        }, IntPtr.Zero);
        if (matches.Count != 1)
            throw new InvalidOperationException("The exact warning did not expose a unique native Always ask checkbox.");
        return SendMessage(matches[0], 0x00F0, IntPtr.Zero, IntPtr.Zero).ToInt64() == 1;
    }

    public static void Click(IntPtr dialog, int x, int y)
    {
        VerifiedButton(dialog, x, y, "Run");
        if (!SetCursorPos(x, y))
            throw new InvalidOperationException("Could not locate the pointer inside the verified Run button.");
        VerifiedButton(dialog, x, y, "Run");
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
}
'@
$expected = @{
  '0.3.0' = @{
    sha256 = '68a95cd2f1573c19919e624fdeef7aeebf2959337c4045b3899911c13aa88854'
    checkout = 'cd1211fbcd1da8a6afec56e784842da6b91a8016'
    source = 'Verify Athena artifact, run 47486030771'
  }
  '0.2.0' = @{
    sha256 = '3db2c2441b3a2c5e4fa159b153a325b263c57a03cb078b45d100b9784fa90fe0'
    checkout = '5990bb689b7f5908a35d8f29a6e250d34e60619f'
    source = 'Public v0.2.0 release manifest and installer'
  }
}
$approved = @{}
$logged = @{}
$wall = [System.Diagnostics.Stopwatch]::StartNew()

function Get-Sha256([string]$Path) {
  $stream = [System.IO.File]::OpenRead($Path)
  $hash = [System.Security.Cryptography.SHA256]::Create()
  try { return [BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
  finally { $stream.Dispose(); $hash.Dispose() }
}

function Save-ApprovalScreenshot([string]$Phase) {
  $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bitmap = [System.Drawing.Bitmap]::new($bounds.Width, $bounds.Height)
  $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
  try {
    $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $bitmap.Save((Join-Path $env:ATHENA_APPROVAL_EVIDENCE "approved-prompt-$Phase.png"), [System.Drawing.Imaging.ImageFormat]::Png)
  } finally {
    $graphics.Dispose()
    $bitmap.Dispose()
  }
}

while ($wall.Elapsed.TotalSeconds -lt 415) {
  Start-Sleep -Milliseconds 800
  if (-not (Test-Path -LiteralPath $env:ATHENA_APPROVAL_PLAN)) { continue }
  try {
    $plan = Get-Content -LiteralPath $env:ATHENA_APPROVAL_PLAN -Raw | ConvertFrom-Json
  } catch {
    continue
  }
  if ($approved[$plan.phase] -or -not $expected.ContainsKey($plan.version)) { continue }
  $pin = $expected[$plan.version]
  $filename = 'Athena-windows-x64-setup.exe'
  $relativePath = "versions\$($plan.version)\$filename"
  $cached = Join-Path $env:ATHENA_APPROVAL_ROOT $relativePath
  foreach ($owner in @(Get-Process -Name powershell -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -eq 'Open File - Security Warning' })) {
    $details = Get-CimInstance Win32_Process -Filter "ProcessId = $($owner.Id)"
    $parent = Get-CimInstance Win32_Process -Filter "ProcessId = $($details.ParentProcessId)"
    if ($parent.Name -ne 'node.exe' -or $parent.CommandLine -notlike "*$env:ATHENA_APPROVAL_PREFIX*\node_modules\@yanaire\athena\athena.mjs*") { continue }

    $window = [System.Windows.Automation.AutomationElement]::FromHandle($owner.MainWindowHandle)
    $controls = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    $names = @($controls | ForEach-Object { $_.Current.Name })
    $run = @($controls | Where-Object { $_.Current.Name.Replace('&', '') -eq 'Run' })
    $always = @($controls | Where-Object { $_.Current.Name.Replace('&', '') -eq 'Always ask before opening this file' })
    $publisher = $names -contains 'Unknown Publisher'
    $matchesFile = @($names | Where-Object { $_ -and $_.IndexOf($relativePath, [StringComparison]::OrdinalIgnoreCase) -ge 0 }).Count -eq 1
    if (-not $logged[$plan.phase]) {
      [Console]::WriteLine(('Prompt for {0}: Run={1}, AlwaysAsk={2}, Publisher={3}, File={4}, expected={5}; controls {6}' -f
        $plan.phase, $run.Count, $always.Count, $publisher, $matchesFile, $relativePath, ($names -join ' | ')))
      $logged[$plan.phase] = $true
    }
    if ($run.Count -ne 1 -or $always.Count -ne 1 -or -not $publisher -or -not $matchesFile) { continue }
    Save-ApprovalScreenshot ('identified-' + $plan.phase)
    $runRect = $run[0].Current.BoundingRectangle
    if ($runRect.IsEmpty) { throw 'The verified Run control has no visible bounds.' }
    $runX = [int]($runRect.X + $runRect.Width / 2)
    $runY = [int]($runRect.Y + $runRect.Height / 2)
    $dialog = $owner.MainWindowHandle
    if (-not [WindowsConsentClick]::Checked($dialog, 'Always ask before opening this file')) {
      throw 'Always ask was not checked. The warning was left pending.'
    }
    if ((Get-Sha256 $cached) -ne $pin.sha256 -or
        (Get-AuthenticodeSignature -LiteralPath $cached).Status -ne 'NotSigned' -or
        (Get-Content -LiteralPath $cached -Stream Zone.Identifier -Raw) -notmatch 'ZoneId=3') {
      throw 'The installer did not match the exact authorized unsigned file and Mark of the Web. The warning was left pending.'
    }

    Save-ApprovalScreenshot $plan.phase
    $record = @{
      checkout = $pin.checkout; source = $pin.source; installerSha256 = $pin.sha256
      installerVersion = $plan.version; phase = $plan.phase; publisher = 'Unknown Publisher'
      authenticode = 'NotSigned'; zoneId = 3; alwaysAskCheckedBeforeRun = $true; ownerPid = $owner.Id
      consent = 'Physical pointer at the verified Run button on the native Windows per-file warning'
      runButtonX = $runX; runButtonY = $runY
    }
    [WindowsConsentClick]::Click($dialog, $runX, $runY)
    $record | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $env:ATHENA_APPROVAL_EVIDENCE "approval-$($plan.phase).json") -Encoding utf8
    $approved[$plan.phase] = $true
  }
}
