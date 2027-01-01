# Drives a window on a hidden desktop: drive.ps1 <desktop> <command>...
# commands: window:<title> (the following ones go to it) | list | tree | shot:<png> | click:<x>,<y> (client pixels) | on:<name>[#<nth>] (clicks that element) | colour:<name>[#<nth>] (at its centre) | wheel:<x>,<y>,<notches, negative down> | type:<text> | key:<vk>[+shift][+ctrl] | file:<path> (chosen in an open dialog) | wait:<ms> | close
param([string] $Desktop, [Parameter(ValueFromRemainingArguments)] [string[]] $Commands)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing.Common, System.Drawing, UIAutomationClient, UIAutomationTypes
$refs = @(Get-ChildItem "$PSHOME\ref\*.dll" | Where-Object Name -ne WindowsBase.dll | ForEach-Object FullName) + @('System.Drawing.Common', 'System.Private.Windows.GdiPlus', 'System.Private.Windows.Core', 'UIAutomationClient', 'UIAutomationTypes', 'WindowsBase' | ForEach-Object { "$PSHOME\$_.dll" } | Where-Object { Test-Path $_ }) | Sort-Object { Split-Path $_ -Leaf } -Unique
Add-Type -ReferencedAssemblies $refs -IgnoreWarnings -TypeDefinition @'
using System; using System.Text; using System.Threading; using System.Collections.Generic;
using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices; using System.Windows.Automation;
public static class Drive {
    delegate bool Enum(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr OpenDesktop(string n, int f, bool i, uint a);
    [DllImport("user32.dll")] static extern bool SetThreadDesktop(IntPtr d);
    [DllImport("user32.dll")] static extern bool EnumDesktopWindows(IntPtr d, Enum e, IntPtr l);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref RECT r);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr pid);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("user32.dll")] static extern bool GetKeyboardState(byte[] s);
    [DllImport("user32.dll")] static extern bool SetKeyboardState(byte[] s);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, string l);
    [DllImport("user32.dll")] static extern IntPtr GetDlgItem(IntPtr h, int id);
    static IntPtr Point(int x, int y) { return (IntPtr)((y << 16) | (x & 0xffff)); }
    public static string Run(string desktop, string[] commands) {
        var log = new StringBuilder(); Exception failure = null;
        var t = new Thread(() => { try { Do(desktop, commands, log); } catch (Exception e) { failure = e; } });
        t.SetApartmentState(ApartmentState.MTA); t.Start(); t.Join();
        if (failure != null) log.AppendLine("ERROR " + failure.ToString());
        return log.ToString();
    }
    static string Title(IntPtr h) { var s = new StringBuilder(200); GetWindowText(h, s, 200); return s.ToString(); }
    static List<IntPtr> Windows(IntPtr d) {
        var windows = new List<IntPtr>();
        EnumDesktopWindows(d, (h, l) => {
            if (IsWindowVisible(h) && Title(h) != "") windows.Add(h);
            return true; }, IntPtr.Zero);
        return windows;
    }
    static void Do(string desktop, string[] commands, StringBuilder log) {
        var d = OpenDesktop(desktop, 0, false, 0x10000000u);
        if (d == IntPtr.Zero) throw new Exception("no desktop " + desktop);
        if (!SetThreadDesktop(d)) throw new Exception("SetThreadDesktop");
        var windows = Windows(d);
        if (windows.Count == 0) throw new Exception("no window");
        var w = windows.Find(h => Title(h).Contains("CodeNomad")); if (w == IntPtr.Zero) w = windows[0]; RECT r; GetClientRect(w, out r);
        foreach (var command in commands) {
            var at = command.IndexOf(':'); var verb = at < 0 ? command : command.Substring(0, at); var arg = at < 0 ? "" : command.Substring(at + 1);
            if (verb == "list") foreach (var h in Windows(d)) { RECT q; GetClientRect(h, out q); log.AppendLine(h + " " + Title(h) + " " + q.R + "x" + q.B); }
            else if (verb == "window") {
                var named = Windows(d).Find(h => Title(h) == arg);
                if (named == IntPtr.Zero) { log.AppendLine("NOT FOUND window " + arg); return; }
                w = named;
            }
            else if (verb == "shot") {
                GetClientRect(w, out r);
                using (var b = new Bitmap(r.R, r.B, PixelFormat.Format32bppArgb)) {
                    using (var g = Graphics.FromImage(b)) { var dc = g.GetHdc(); var ok = PrintWindow(w, dc, 3); g.ReleaseHdc(dc); log.AppendLine("shot " + ok + " " + r.R + "x" + r.B); }
                    b.Save(arg, ImageFormat.Png);
                }
            }
            else if (verb == "click") { var p = arg.Split(','); var pt = Point(int.Parse(p[0]), int.Parse(p[1]));
                PostMessage(w, 0x200, IntPtr.Zero, pt); Thread.Sleep(80); PostMessage(w, 0x201, (IntPtr)1, pt); Thread.Sleep(80); PostMessage(w, 0x202, IntPtr.Zero, pt); Thread.Sleep(400); }
            else if (verb == "wheel") { var p = arg.Split(','); var at_ = new RECT(); ClientToScreen(w, ref at_);
                PostMessage(w, 0x200, IntPtr.Zero, Point(int.Parse(p[0]), int.Parse(p[1]))); Thread.Sleep(80);
                PostMessage(w, 0x20A, (IntPtr)(int.Parse(p[2]) * 120 << 16), Point(at_.L + int.Parse(p[0]), at_.T + int.Parse(p[1]))); Thread.Sleep(400); }
            else if (verb == "on" || verb == "colour") {
                var origin = new RECT(); ClientToScreen(w, ref origin); var parts = arg.Split('#'); var nth = parts.Length > 1 ? int.Parse(parts[1]) : 0;
                var found = AutomationElement.FromHandle(w).FindAll(TreeScope.Descendants, new PropertyCondition(AutomationElement.NameProperty, parts[0]));
                if (found.Count <= nth) { log.AppendLine("NOT FOUND " + arg); return; }
                var b = found[nth].Current.BoundingRectangle; var pt = Point((int)(b.X + b.Width / 2) - origin.L, (int)(b.Y + b.Height / 2) - origin.T);
                if (verb == "colour") {
                    GetClientRect(w, out r);
                    using (var shot = new Bitmap(r.R, r.B, PixelFormat.Format32bppArgb)) {
                        using (var g = Graphics.FromImage(shot)) { var dc = g.GetHdc(); PrintWindow(w, dc, 3); g.ReleaseHdc(dc); }
                        var c = shot.GetPixel((int)(b.X + b.Width / 2) - origin.L, (int)(b.Y + b.Height / 2) - origin.T); log.AppendLine("colour " + c.R + "," + c.G + "," + c.B);
                    }
                    continue;
                }
                PostMessage(w, 0x200, IntPtr.Zero, pt); Thread.Sleep(80); PostMessage(w, 0x201, (IntPtr)1, pt); Thread.Sleep(80); PostMessage(w, 0x202, IntPtr.Zero, pt); Thread.Sleep(600);
            }
            else if (verb == "type") { foreach (var ch in arg) { PostMessage(w, 0x102, (IntPtr)ch, (IntPtr)1); Thread.Sleep(15); } Thread.Sleep(300); }
            else if (verb == "key") {
                var parts = arg.Split('+'); var vk = int.Parse(parts[0]);
                // A held modifier is read from the keyboard state, which the window's thread shares while attached.
                var me = GetCurrentThreadId(); var them = GetWindowThreadProcessId(w, IntPtr.Zero); var keys = new byte[256];
                var held = parts.Length > 1;
                if (held) { AttachThreadInput(me, them, true); GetKeyboardState(keys); var down = (byte[])keys.Clone();
                    for (var i = 1; i < parts.Length; i++) down[parts[i] == "shift" ? 0x10 : 0x11] = 0x80; SetKeyboardState(down); }
                PostMessage(w, 0x100, (IntPtr)vk, (IntPtr)1); PostMessage(w, 0x101, (IntPtr)vk, unchecked((IntPtr)(int)0xC0000001)); Thread.Sleep(400);
                if (held) { SetKeyboardState(keys); AttachThreadInput(me, them, false); }
            }
            else if (verb == "file") { SendMessage(GetDlgItem(w, 1148), 0xC, IntPtr.Zero, arg); Thread.Sleep(200); PostMessage(w, 0x111, (IntPtr)1, GetDlgItem(w, 1)); Thread.Sleep(600); }
            else if (verb == "wait") Thread.Sleep(int.Parse(arg));
            else if (verb == "close") PostMessage(w, 0x10, IntPtr.Zero, IntPtr.Zero);
            else if (verb == "tree") Walk(AutomationElement.FromHandle(w), 0, log);
        }
    }
    static void Walk(AutomationElement e, int depth, StringBuilder log) {
        var walker = TreeWalker.RawViewWalker;
        var c = e.Current; var b = c.BoundingRectangle;
        if (c.Name != "" || depth == 0) log.AppendLine(new string(' ', Math.Min(depth, 8)) + c.ControlType.ProgrammaticName.Replace("ControlType.", "") + " '" + c.Name + "' " + (b.IsEmpty ? "" : (int)b.X + "," + (int)b.Y + " " + (int)b.Width + "x" + (int)b.Height));
        for (var child = walker.GetFirstChild(e); child != null; child = walker.GetNextSibling(child)) Walk(child, depth + 1, log);
    }
}
'@
[Drive]::Run($Desktop, $Commands)
