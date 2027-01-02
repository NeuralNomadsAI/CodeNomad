# Drives a window on a hidden desktop: drive.ps1 <desktop> <command>...
# commands: window:<title, or the number list gives> (the following ones go to it) | list | tree | shot:<png> | click:<x>,<y> (client pixels) | rclick:<x>,<y> | on:<accessible name>[#n] | colour:<accessible name>[#n] (at its centre) | time:<name to press>\|<name awaited> (how long until it shows) | type:<text> | key:<vk>[+shift][+ctrl][+alt] | file:<path> (chosen in an open dialog) | wait:<ms> | close
#   hover:<x>,<y> | over:<accessible name>[#n] | drag:<x>,<y>,<x>,<y> | down:<x>,<y> and up:<x>,<y> | wheel:<x>,<y>,<notches, negative down> | size:<w>x<h> (client pixels) | scale:<percent>
#   watch (asks the window for an answer every 100 ms, during the commands after it) | watched (ends it: how long an answer took at worst, how many took over 50 ms, and when the longest came)
#   focus (what has the keyboard) | tab:<n> (Tab n times, and what has the keyboard after each)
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
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hh, uint flags);
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, ref RECT l, uint flags, uint ms, out IntPtr result);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr pid);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool on);
    [DllImport("user32.dll")] static extern bool SetKeyboardState(byte[] keys);
    [DllImport("user32.dll")] static extern bool GetKeyboardState(byte[] keys);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, string l);
    [DllImport("user32.dll")] static extern IntPtr GetDlgItem(IntPtr h, int id);
    /// The window reads Ctrl, Shift and Alt from its thread's keyboard, which posted keys do not change.
    static void Key(IntPtr w, string arg) {
        var parts = arg.Split('+'); var vk = int.Parse(Array.Find(parts, p => char.IsDigit(p[0])));
        var keys = new byte[256]; var was = new byte[256]; var theirs = GetWindowThreadProcessId(w, IntPtr.Zero); var ours = GetCurrentThreadId();
        var held = parts.Length > 1 && AttachThreadInput(ours, theirs, true);
        if (parts.Length > 1 && !held) throw new Exception("AttachThreadInput");
        if (held) { GetKeyboardState(was); foreach (var p in parts) { if (p == "shift") keys[0x10] = keys[0xA0] = 0x80; if (p == "ctrl") keys[0x11] = keys[0xA2] = 0x80; if (p == "alt") keys[0x12] = keys[0xA4] = 0x80; } SetKeyboardState(keys); }
        var alt = Array.IndexOf(parts, "alt") >= 0; var flag = alt ? 0x20000001 : 1;
        PostMessage(w, alt ? 0x104u : 0x100u, (IntPtr)vk, (IntPtr)flag); Thread.Sleep(held ? 150 : 0);
        PostMessage(w, alt ? 0x105u : 0x101u, (IntPtr)vk, unchecked((IntPtr)(int)(0xC0000001 | (uint)flag))); Thread.Sleep(held ? 150 : 400);
        if (held) { SetKeyboardState(was); AttachThreadInput(ours, theirs, false); Thread.Sleep(200); }
    }
    static volatile bool watching; static Thread watcher; static List<double[]> waits; static bool deaf;
    static string Focus(IntPtr w) {
        var e = AutomationElement.FromHandle(w).FindFirst(TreeScope.Descendants, new PropertyCondition(AutomationElement.HasKeyboardFocusProperty, true));
        if (e == null) return "nothing"; var b = e.Current.BoundingRectangle;
        return e.Current.ControlType.ProgrammaticName.Replace("ControlType.", "") + " '" + e.Current.Name + "' " + (b.IsEmpty ? "" : (int)b.X + "," + (int)b.Y + " " + (int)b.Width + "x" + (int)b.Height);
    }
    static IntPtr Point(int x, int y) { return (IntPtr)((y << 16) | (x & 0xffff)); }
    public static string Run(string desktop, string[] commands) {
        var log = new StringBuilder(); Exception failure = null;
        var t = new Thread(() => { try { Do(desktop, commands, log); } catch (Exception e) { failure = e; } });
        t.SetApartmentState(ApartmentState.MTA); t.Start(); t.Join();
        if (failure != null) log.AppendLine("ERROR " + failure.ToString());
        return log.ToString();
    }
    static uint Owner(IntPtr h) { uint id; GetWindowThreadProcessId(h, out id); return id; }
    static string Title(IntPtr h) { var s = new StringBuilder(200); GetWindowText(h, s, 200); return s.ToString(); }
    static List<IntPtr> Windows(IntPtr d) {
        var windows = new List<IntPtr>();
        EnumDesktopWindows(d, (h, l) => {
            if (IsWindowVisible(h) && Title(h) != "") windows.Add(h);
            return true; }, IntPtr.Zero);
        // Every window of the application: its others bear their own titles.
        var app = windows.Find(h => Title(h).Contains("CodeNomad"));
        return app == IntPtr.Zero ? windows : windows.FindAll(h => Owner(h) == Owner(app));
    }
    static void Do(string desktop, string[] commands, StringBuilder log) {
        var d = OpenDesktop(desktop, 0, false, 0x10000000u);
        if (d == IntPtr.Zero) throw new Exception("no desktop " + desktop);
        if (!SetThreadDesktop(d)) throw new Exception("SetThreadDesktop");
        var windows = Windows(d);
        if (windows.Count == 0) throw new Exception("no window");
        var w = windows[0]; RECT r; GetClientRect(w, out r);
        foreach (var command in commands) {
            var at = command.IndexOf(':'); var verb = at < 0 ? command : command.Substring(0, at); var arg = at < 0 ? "" : command.Substring(at + 1);
            if (verb == "list") foreach (var h in Windows(d)) { RECT q; GetClientRect(h, out q); log.AppendLine(h + " " + Title(h) + " " + q.R + "x" + q.B); }
            else if (verb == "window") {
                var named = Windows(d).Find(h => Title(h) == arg || h.ToString() == arg);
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
            else if (verb == "on" || verb == "over" || verb == "colour") {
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
                PostMessage(w, 0x200, IntPtr.Zero, pt); Thread.Sleep(verb == "over" ? 500 : 80); if (verb == "over") continue; PostMessage(w, 0x201, (IntPtr)1, pt); Thread.Sleep(80); PostMessage(w, 0x202, IntPtr.Zero, pt); Thread.Sleep(600);
            }
            else if (verb == "time") { var parts = arg.Split('|'); var root = AutomationElement.FromHandle(w); var origin = new RECT(); ClientToScreen(w, ref origin);
                var press = root.FindFirst(TreeScope.Descendants, new PropertyCondition(AutomationElement.NameProperty, parts[0]));
                if (press == null) { log.AppendLine("NOT FOUND " + parts[0]); return; }
                var b = press.Current.BoundingRectangle; var pt = Point((int)(b.X + b.Width / 2) - origin.L, (int)(b.Y + b.Height / 2) - origin.T);
                PostMessage(w, 0x200, IntPtr.Zero, pt); Thread.Sleep(80); PostMessage(w, 0x201, (IntPtr)1, pt); Thread.Sleep(30); PostMessage(w, 0x202, IntPtr.Zero, pt);
                var took = System.Diagnostics.Stopwatch.StartNew();
                while (root.FindFirst(TreeScope.Descendants, new PropertyCondition(AutomationElement.NameProperty, parts[1])) == null) { if (took.ElapsedMilliseconds > 10000) { log.AppendLine("NOT FOUND " + parts[1]); return; } Thread.Sleep(5); }
                log.AppendLine("shown " + took.ElapsedMilliseconds + " ms"); }
            else if (verb == "type") { foreach (var ch in arg) { PostMessage(w, 0x102, (IntPtr)ch, (IntPtr)1); Thread.Sleep(15); } Thread.Sleep(300); }
            else if (verb == "key") Key(w, arg);
            else if (verb == "file") { SendMessage(GetDlgItem(w, 1148), 0xC, IntPtr.Zero, arg); Thread.Sleep(200); PostMessage(w, 0x111, (IntPtr)1, GetDlgItem(w, 1)); Thread.Sleep(600); }
            else if (verb == "hover") { var p = arg.Split(','); PostMessage(w, 0x200, IntPtr.Zero, Point(int.Parse(p[0]), int.Parse(p[1]))); Thread.Sleep(500); }
            else if (verb == "drag") { var p = Array.ConvertAll(arg.Split(','), int.Parse); PostMessage(w, 0x200, IntPtr.Zero, Point(p[0], p[1])); Thread.Sleep(80); PostMessage(w, 0x201, (IntPtr)1, Point(p[0], p[1])); Thread.Sleep(80);
                for (var i = 1; i <= 10; i++) { PostMessage(w, 0x200, (IntPtr)1, Point(p[0] + (p[2] - p[0]) * i / 10, p[1] + (p[3] - p[1]) * i / 10)); Thread.Sleep(30); } PostMessage(w, 0x202, IntPtr.Zero, Point(p[2], p[3])); Thread.Sleep(400); }
            else if (verb == "rclick") { var p = arg.Split(','); var pt = Point(int.Parse(p[0]), int.Parse(p[1]));
                PostMessage(w, 0x200, IntPtr.Zero, pt); Thread.Sleep(80); PostMessage(w, 0x204, (IntPtr)2, pt); Thread.Sleep(80); PostMessage(w, 0x205, IntPtr.Zero, pt); Thread.Sleep(400); }
            else if (verb == "down" || verb == "up") { var p = arg.Split(','); var pt = Point(int.Parse(p[0]), int.Parse(p[1])); PostMessage(w, 0x200, IntPtr.Zero, pt); Thread.Sleep(80); PostMessage(w, verb == "down" ? 0x201u : 0x202u, (IntPtr)(verb == "down" ? 1 : 0), pt); }
            else if (verb == "wheel") { var p = Array.ConvertAll(arg.Split(','), int.Parse); var origin = new RECT(); ClientToScreen(w, ref origin); PostMessage(w, 0x200, IntPtr.Zero, Point(p[0], p[1])); Thread.Sleep(80); PostMessage(w, 0x20A, (IntPtr)(p[2] * 120 << 16), Point(p[0] + origin.L, p[1] + origin.T)); Thread.Sleep(30); }
            else if (verb == "size") { var p = arg.Split('x'); RECT o, c; GetWindowRect(w, out o); GetClientRect(w, out c);
                SetWindowPos(w, IntPtr.Zero, 0, 0, int.Parse(p[0]) + o.R - o.L - c.R, int.Parse(p[1]) + o.B - o.T - c.B, 0x0016); Thread.Sleep(600); }
            else if (verb == "scale") { var dpi = int.Parse(arg) * 96 / 100; RECT o; GetWindowRect(w, out o); IntPtr done;
                var ok = SendMessageTimeout(w, 0x2E0, (IntPtr)(dpi << 16 | dpi), ref o, 0, 5000, out done); if (ok == IntPtr.Zero) log.AppendLine("scale refused " + Marshal.GetLastWin32Error()); Thread.Sleep(800); }
            else if (verb == "watch") {
                waits = new List<double[]>(); watching = true; deaf = false; var of = w;
                watcher = new Thread(() => { IntPtr done; RECT none = new RECT(); SetThreadDesktop(OpenDesktop(desktop, 0, false, 0x10000000)); var all = System.Diagnostics.Stopwatch.StartNew(); while (watching) {
                    var from = all.Elapsed.TotalMilliseconds; var ok = SendMessageTimeout(of, 0, IntPtr.Zero, ref none, 0, 10000, out done); var took = all.Elapsed.TotalMilliseconds - from; waits.Add(new[] { took, from });
                    if (ok == IntPtr.Zero && took < 9000) { deaf = true; return; }
                    Thread.Sleep(Math.Max(0, 100 - (int)took));
                } }); watcher.IsBackground = true; watcher.Start();
            }
            else if (verb == "watched") {
                watching = false; watcher.Join(); if (deaf) throw new Exception("the window could not be asked"); waits.Sort((x, y) => y[0].CompareTo(x[0]));
                log.Append("answers in " + (int)Math.Ceiling(waits[0][0]) + " ms at worst, 99% " + (int)Math.Ceiling(waits[waits.Count / 100][0]) + " ms, " + waits.FindAll(x => x[0] > 50).Count + " of " + waits.Count + " over 50 ms");
                foreach (var x in waits.FindAll(x => x[0] > 50).GetRange(0, Math.Min(8, waits.FindAll(x => x[0] > 50).Count))) log.Append(", " + (int)x[0] + " ms at " + (x[1] / 1000).ToString("0.0") + " s"); log.AppendLine();
            }
            else if (verb == "focus") log.AppendLine(Focus(w));
            else if (verb == "tab") for (var i = 0; i < int.Parse(arg); i++) { Key(w, "9"); log.AppendLine(Focus(w)); }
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
