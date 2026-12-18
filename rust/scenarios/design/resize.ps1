# Sizes the chase session's Apex window (outer size, physical px) so the design shots cover three widths.
#   powershell -File resize.ps1 -ProcessId <pid> -Width 1100 -Height 720
param([int]$ProcessId, [int]$Width, [int]$Height)
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int hh, uint f);
}
"@
$h = (Get-Process -Id $ProcessId).MainWindowHandle
if ($h -eq 0) { Write-Error "no window"; exit 1 }
# SWP_NOZORDER | SWP_NOACTIVATE
[void][W]::SetWindowPos($h, [IntPtr]::Zero, 20, 20, $Width, $Height, 0x0014)
