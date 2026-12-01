param([int]$AppProcessId, [string]$Destination)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AthenaSmokeWindow {
  [StructLayout(LayoutKind.Sequential)]
  public struct Bounds { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Bounds bounds);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr context, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[void][AthenaSmokeWindow]::SetProcessDPIAware()
$window = (Get-Process -Id $AppProcessId).MainWindowHandle
$bounds = [AthenaSmokeWindow+Bounds]::new()
if ($window -eq [IntPtr]::Zero -or ![AthenaSmokeWindow]::GetWindowRect($window, [ref]$bounds)) { throw 'Installed app window not found.' }
$bitmap = [Drawing.Bitmap]::new($bounds.Right - $bounds.Left, $bounds.Bottom - $bounds.Top)
try {
  $graphics = [Drawing.Graphics]::FromImage($bitmap)
  try {
    $context = $graphics.GetHdc()
    try {
      if (![AthenaSmokeWindow]::PrintWindow($window, $context, 2)) { throw 'Window capture unavailable.' }
    } finally { $graphics.ReleaseHdc($context) }
  } finally { $graphics.Dispose() }
  $colors = [Collections.Generic.HashSet[int]]::new()
  for ($x = 0; $x -lt $bitmap.Width; $x += 16) {
    for ($y = 0; $y -lt $bitmap.Height; $y += 16) { [void]$colors.Add($bitmap.GetPixel($x, $y).ToArgb()) }
  }
  if ($colors.Count -lt 4) { throw 'The compositor returned a blank window.' }
  $bitmap.Save($Destination, [Drawing.Imaging.ImageFormat]::Png)
} finally { $bitmap.Dispose() }
