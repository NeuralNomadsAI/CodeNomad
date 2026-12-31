# Saves the trial's window, composed, as a PNG. Runs on that window's desktop.
param([string] $Path)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Win {
    public delegate bool Each(IntPtr h, IntPtr l);
    public struct Rect { public int L, T, R, B; }
    [DllImport("user32.dll")] public static extern bool EnumWindows(Each f, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
"@
[void][Win]::SetProcessDPIAware()
Start-Sleep 1
$script:window = [IntPtr]::Zero
[void][Win]::EnumWindows({ param($h, $l) $name = [Text.StringBuilder]::new(99); [void][Win]::GetWindowText($h, $name, 99)
    if ("$name" -eq 'Web view trial') { $script:window = $h; return $false }; $true }, [IntPtr]::Zero)
$r = [Win+Rect]::new(); [void][Win]::GetWindowRect($window, [ref]$r)
$image = [Drawing.Bitmap]::new($r.R - $r.L, $r.B - $r.T)
$g = [Drawing.Graphics]::FromImage($image); $dc = $g.GetHdc()
[void][Win]::PrintWindow($window, $dc, 2) # PW_RENDERFULLCONTENT
$g.ReleaseHdc($dc); $image.Save($Path)