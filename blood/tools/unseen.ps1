# Dot-sourced by bl.ps1. Starts a program on a desktop nobody sees: no window or console that it or its tests open shows
# up or takes the keyboard from the user. It keeps this script's output, folder and environment.
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class Unseen {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Startup {
        public int cb; public string reserved, desktop, title; public int x, y, w, h, cols, rows, fill, flags;
        public short show, cb2; public IntPtr reserved2, input, output, error; }
    [StructLayout(LayoutKind.Sequential)] struct Info { public IntPtr process, thread; public int pid, tid; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr mode, int flags, uint access, IntPtr security);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool CreateProcess(string app, string line, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string folder, ref Startup s, out Info i);
    [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int which);
    [DllImport("kernel32.dll")] static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    static IntPtr Std(int which) { var h = GetStdHandle(which); SetHandleInformation(h, 1, 1); return h; }
    public static System.Diagnostics.Process Start(string line, string folder) {
        // The desktop lives as long as this script, or a program on it.
        if (CreateDesktop("cn-unseen", IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero) == IntPtr.Zero) throw new System.ComponentModel.Win32Exception();
        var s = new Startup { desktop = "cn-unseen", flags = 0x100, input = Std(-10), output = Std(-11), error = Std(-12) }; s.cb = Marshal.SizeOf(s);
        Info i;
        // One console without a window, which every program under it shares.
        if (!CreateProcess(null, line, IntPtr.Zero, IntPtr.Zero, true, 0x08000000, IntPtr.Zero, folder, ref s, out i)) throw new System.ComponentModel.Win32Exception();
        var p = System.Diagnostics.Process.GetProcessById(i.pid); var held = p.SafeHandle;   // held, so that its exit code can be read
        CloseHandle(i.thread); CloseHandle(i.process);
        return p;
    }
}
"@
function Start-Unseen([string] $Program, [string[]] $Arguments, [string] $Folder) {
    $quoted = @($Program) + $Arguments | ForEach-Object { if ($_ -eq '' -or $_ -match '[\s"]') { '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' } else { $_ } }
    [Unseen]::Start($quoted -join ' ', $Folder)
}