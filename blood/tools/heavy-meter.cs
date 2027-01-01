// Measures any Windows application from outside, the same way for all: messages posted to its window on a hidden
// desktop, its pixels read back, and the moment of each DXGI present caught by a breakpoint. It asks nothing of the
// application, so two toolkits compare. Used by heavy.ps1.
using System; using System.Collections.Concurrent; using System.Collections.Generic; using System.Diagnostics; using System.Drawing; using System.Drawing.Imaging;
using System.Linq; using System.Runtime.InteropServices; using System.Text; using System.Threading; using System.Windows.Automation;

public static class Meter {
    delegate bool Each(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr OpenDesktop(string n, int f, bool i, uint a);
    [DllImport("user32.dll")] static extern bool SetThreadDesktop(IntPtr d);
    [DllImport("user32.dll")] static extern bool EnumDesktopWindows(IntPtr d, Each e, IntPtr l);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref RECT r);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int b, uint flags);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr result);
    [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleDC(IntPtr dc);
    [DllImport("gdi32.dll")] static extern IntPtr CreateDIBSection(IntPtr dc, int[] info, uint usage, out IntPtr bits, IntPtr section, uint offset);
    [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr dc, IntPtr o);
    [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint ms);

    static readonly BlockingCollection<Action> work = new BlockingCollection<Action>();
    static IntPtr desktop, window, dc, bits; static int width, height, pid; static int[] now, before;
    static double Ms(long ticks) { return ticks * 1000.0 / Stopwatch.Frequency; }

    // Everything that touches the window runs on one thread of its desktop.
    static T On<T>(Func<T> f) {
        T value = default(T); Exception failure = null;
        using (var done = new ManualResetEventSlim()) {
            work.Add(() => { try { value = f(); } catch (Exception e) { failure = e; } done.Set(); }); done.Wait();
        }
        if (failure != null) throw new Exception(failure.Message, failure);
        return value;
    }
    public static void Open(string name) {
        timeBeginPeriod(1);
        var t = new Thread(() => { foreach (var a in work.GetConsumingEnumerable()) a(); }) { IsBackground = true };
        t.SetApartmentState(ApartmentState.MTA); t.Start();
        On(() => { desktop = OpenDesktop(name, 0, false, 0x10000000u); if (desktop == IntPtr.Zero || !SetThreadDesktop(desktop)) throw new Exception("no desktop " + name); return 0; });
    }
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int n);
    // Windows calls a window visible that the application still hides until its first picture (cloaked).
    static bool Seen(IntPtr h) { int cloaked; return IsWindowVisible(h) && (DwmGetWindowAttribute(h, 14, out cloaked, 4) != 0 || (cloaked & 1) == 0); }
    /// Waits until the main window of a process can be seen; the milliseconds since the process started.
    public static double Attach(int process, int timeout) { return On(() => {
        pid = process; window = IntPtr.Zero; var limit = Stopwatch.StartNew(); var started = Process.GetProcessById(pid).StartTime;
        while (limit.ElapsedMilliseconds < timeout) {
            EnumDesktopWindows(desktop, (h, l) => { int p; RECT r; GetWindowThreadProcessId(h, out p); GetClientRect(h, out r);
                if (p == pid && Seen(h) && r.R > 600) { window = h; return false; } return true; }, IntPtr.Zero);
            if (window != IntPtr.Zero) {
                var at = (DateTime.Now - started).TotalMilliseconds; dc = CreateCompatibleDC(IntPtr.Zero); Size(); return at;
            }
            Thread.Sleep(2);
        }
        throw new Exception("no window"); }); }
    /// Gives the window the same inside for every application.
    public static void Resize(int w, int h) { On(() => { RECT r; for (int i = 0; i < 2; i++) { GetClientRect(window, out r); RECT o; GetWindowRect(window, out o); SetWindowPos(window, IntPtr.Zero, 0, 0, o.R - o.L + w - r.R, o.B - o.T + h - r.B, 0x16); Thread.Sleep(300); } Size(); return 0; }); }
    static void Size() {
        RECT r; GetClientRect(window, out r); width = r.R; height = r.B;
        SelectObject(dc, CreateDIBSection(dc, new[] { 40, width, -height, 1 | 32 << 16, 0, 0, 0, 0, 0, 0 }, 0, out bits, IntPtr.Zero, 0));
        now = new int[width * height]; before = new int[width * height];
    }
    // A pixel changed when a colour moved by more than 8 levels of 255: `ui` draws its first pictures on the processor and the
    // next ones on the card, whose edges of letters differ by less than the eye sees.
    static bool Differs(int a, int b) { return a != b && (Math.Abs((a & 255) - (b & 255)) > 8 || Math.Abs((a >> 8 & 255) - (b >> 8 & 255)) > 8 || Math.Abs((a >> 16 & 255) - (b >> 16 & 255)) > 8); }
    static int Changed() {
        PrintWindow(window, dc, 3); var old = before; before = now; now = old; Marshal.Copy(bits, now, 0, now.Length);
        int n = 0; for (int i = 0; i < now.Length; i++) if (Differs(now[i], before[i])) n++; return n;
    }
    /// Runs the input, then watches the pixels until nothing but a caret moved for `quiet` milliseconds.
    /// Gives the milliseconds from the input to the first and to the last change, and since the process started.
    public static double[] Settle(string input, int quiet, int timeout) { return On(() => {
        Changed(); var clock = Stopwatch.StartNew(); if (input != "") Input(input);
        double first = -1, last = 0;
        while (clock.ElapsedMilliseconds < timeout && clock.Elapsed.TotalMilliseconds - last < quiet) {
            if (Changed() > 400) { last = clock.Elapsed.TotalMilliseconds; if (first < 0) first = last; }
            Thread.Sleep(1);
        }
        return new[] { first, last, (DateTime.Now - Process.GetProcessById(pid).StartTime).TotalMilliseconds - clock.Elapsed.TotalMilliseconds + last }; }); }
    public static void Shot(string file) { On(() => { Changed(); using (var b = new Bitmap(width, height, width * 4, PixelFormat.Format32bppRgb, bits)) b.Save(file, ImageFormat.Png); return 0; }); }

    static IntPtr Point(int x, int y) { return (IntPtr)((y << 16) | (x & 0xffff)); }
    static int turn;
    static void Input(string command) {
        var at = command.IndexOf(':'); var verb = at < 0 ? command : command.Substring(0, at); var arg = at < 0 ? "" : command.Substring(at + 1);
        if (verb == "click" || verb == "wheel") {
            var p = arg.Split(','); int x = int.Parse(p[0]) + (++turn & 1), y = int.Parse(p[1]);
            PostMessage(window, 0x200, IntPtr.Zero, Point(x, y));
            if (verb == "click") { PostMessage(window, 0x201, (IntPtr)1, Point(x, y)); PostMessage(window, 0x202, IntPtr.Zero, Point(x, y)); }
            else { var o = new RECT(); ClientToScreen(window, ref o); PostMessage(window, 0x20A, (IntPtr)(int.Parse(p[2]) << 16), Point(x + o.L, y + o.T)); }
        }
        else if (verb == "key") { var vk = (IntPtr)int.Parse(arg); PostMessage(window, 0x100, vk, (IntPtr)1); PostMessage(window, 0x101, vk, unchecked((IntPtr)(int)0xC0000001)); }
        else if (verb == "type") foreach (var c in arg) PostMessage(window, 0x102, (IntPtr)c, (IntPtr)1);
        else if (verb == "close") PostMessage(window, 0x10, IntPtr.Zero, IntPtr.Zero);
        else throw new Exception("unknown input " + command);
    }
    public static void Send(string command) { On(() => { Input(command); return 0; }); }
    /// The centre of the nth element with one of these names (separated by |), as "x,y", or empty.
    public static string Find(string names, int nth) { return On(() => {
        var o = new RECT(); ClientToScreen(window, ref o);
        foreach (var name in names.Split('|')) {
            var found = AutomationElement.FromHandle(window).FindAll(TreeScope.Descendants, new PropertyCondition(AutomationElement.NameProperty, name)).Cast<AutomationElement>()
                .Select(e => e.Current.BoundingRectangle).Where(b => !b.IsEmpty && b.Width > 0).ToList();
            if (found.Count > nth) return (int)(found[nth].X + found[nth].Width / 2 - o.L) + "," + (int)(found[nth].Y + found[nth].Height / 2 - o.T);
        }
        return ""; }); }

    // ---- Frames: a debugger that only notes when the process calls Present.
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool DebugActiveProcess(int pid);
    [DllImport("kernel32.dll")] static extern bool DebugActiveProcessStop(int pid);
    [DllImport("kernel32.dll")] static extern bool DebugSetProcessKillOnExit(bool kill);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool WaitForDebugEvent(IntPtr e, uint ms);
    [DllImport("kernel32.dll")] static extern bool ContinueDebugEvent(int pid, int tid, uint status);
    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint access, bool inherit, int tid);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool GetThreadContext(IntPtr t, IntPtr c);
    [DllImport("kernel32.dll")] static extern bool SetThreadContext(IntPtr t, IntPtr c);
    [DllImport("kernel32.dll")] static extern bool ReadProcessMemory(IntPtr p, IntPtr at, byte[] b, IntPtr n, IntPtr got);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool WriteProcessMemory(IntPtr p, IntPtr at, byte[] b, IntPtr n, IntPtr got);
    [DllImport("kernel32.dll")] static extern bool FlushInstructionCache(IntPtr p, IntPtr at, IntPtr n);
    [DllImport("d3d11.dll")] static extern int D3D11CreateDevice(IntPtr adapter, int type, IntPtr sw, uint flags, IntPtr levels, uint n, uint sdk, out IntPtr device, IntPtr level, IntPtr context);
    [DllImport("dxgi.dll")] static extern int CreateDXGIFactory2(uint flags, ref Guid iid, out IntPtr factory);
    delegate int ForComposition(IntPtr self, IntPtr device, int[] desc, IntPtr output, out IntPtr chain);
    static long[] presents;
    static long[] Presents() {
        if (presents != null) return presents;
        IntPtr device, factory, chain; var iid = new Guid("50c83a1c-e072-4c48-87b0-3630fa36a6d0");
        Marshal.ThrowExceptionForHR(D3D11CreateDevice(IntPtr.Zero, 1, IntPtr.Zero, 0x20, IntPtr.Zero, 0, 7, out device, IntPtr.Zero, IntPtr.Zero));
        Marshal.ThrowExceptionForHR(CreateDXGIFactory2(0, ref iid, out factory));
        var make = Marshal.GetDelegateForFunctionPointer<ForComposition>(Marshal.ReadIntPtr(Marshal.ReadIntPtr(factory), 24 * 8));
        // 64x64 BGRA, one sample, render target, two buffers, stretched, flip sequential, premultiplied.
        Marshal.ThrowExceptionForHR(make(factory, device, new[] { 64, 64, 87, 0, 1, 0, 0x20, 2, 0, 3, 1, 0 }, IntPtr.Zero, out chain));
        var table = Marshal.ReadIntPtr(chain); return presents = new[] { Marshal.ReadInt64(table, 8 * 8), Marshal.ReadInt64(table, 22 * 8) };
    }
    static List<long> frames; static volatile bool tracing; static Thread tracer; static string traceFailure;
    public static void Trace() {
        var targets = Presents(); frames = new List<long>(); tracing = true; traceFailure = null;
        using (var ready = new ManualResetEventSlim()) {
            tracer = new Thread(() => { try { Debug(targets, ready); } catch (Exception e) { traceFailure = e.Message; ready.Set(); } }) { Priority = ThreadPriority.Highest }; tracer.Start(); ready.Wait();
        }
        if (traceFailure != null) throw new Exception(traceFailure);
    }
    static void Debug(long[] targets, ManualResetEventSlim ready) {
        var process = OpenProcess(0x1F0FFF, false, pid);
        if (!DebugActiveProcess(pid)) throw new Exception("debug " + Marshal.GetLastWin32Error());
        DebugSetProcessKillOnExit(false);
        var original = new byte[targets.Length][]; var trap = new byte[] { 0xCC }; var one = (IntPtr)1;
        Action<int, byte[]> put = (i, b) => { if (!WriteProcessMemory(process, (IntPtr)targets[i], b, one, IntPtr.Zero)) throw new Exception("write " + Marshal.GetLastWin32Error()); FlushInstructionCache(process, (IntPtr)targets[i], one); };
        var e = Marshal.AllocHGlobal(256); var raw = Marshal.AllocHGlobal(1232 + 16); var c = (IntPtr)(((long)raw + 15) & ~15L);
        var stepping = new Dictionary<int, int>(); bool armed = false;
        while (true) {
            // An application that never stops drawing is left all the same.
            if (armed && !tracing && stepping.Count == 0) break;
            if (!WaitForDebugEvent(e, 20)) {
                if (!armed) { for (int i = 0; i < targets.Length; i++) { original[i] = new byte[1]; ReadProcessMemory(process, (IntPtr)targets[i], original[i], one, IntPtr.Zero); put(i, trap); } armed = true; ready.Set(); }
                continue;
            }
            var at = Stopwatch.GetTimestamp(); int code = Marshal.ReadInt32(e), tid = Marshal.ReadInt32(e, 8); uint status = 0x00010002;
            if (code == 1) {
                var exception = (uint)Marshal.ReadInt32(e, 16); var address = Marshal.ReadInt64(e, 32); var k = Array.IndexOf(targets, address);
                if (exception == 0x80000003 && armed && k >= 0) {
                    lock (frames) frames.Add(at);
                    Context(tid, c, () => { Marshal.WriteInt64(c, 0xF8, address); Marshal.WriteInt32(c, 0x44, Marshal.ReadInt32(c, 0x44) | 0x100); });
                    put(k, original[k]); stepping[tid] = k;
                }
                else if (exception == 0x80000004 && stepping.ContainsKey(tid)) { put(stepping[tid], tracing ? trap : original[stepping[tid]]); stepping.Remove(tid); }
                else if (exception != 0x80000003) status = 0x80010001;
            }
            else if (code == 3 || code == 6) { var file = Marshal.ReadIntPtr(e, 16); if (file != IntPtr.Zero) CloseHandle(file); }
            ContinueDebugEvent(Marshal.ReadInt32(e, 4), tid, status);
            if (code == 5) { traceFailure = "the process ended"; return; }
        }
        for (int i = 0; i < targets.Length; i++) put(i, original[i]);
        // What was already waiting is let through before leaving.
        while (WaitForDebugEvent(e, 50)) {
            int tid = Marshal.ReadInt32(e, 8); var k = Marshal.ReadInt32(e) == 1 ? Array.IndexOf(targets, Marshal.ReadInt64(e, 32)) : -1;
            if (k >= 0) Context(tid, c, () => Marshal.WriteInt64(c, 0xF8, targets[k]));
            // An error of the application stays its own: called handled, it would go on with broken data.
            var own = Marshal.ReadInt32(e) != 1 || (uint)Marshal.ReadInt32(e, 16) == 0x80000003 || (uint)Marshal.ReadInt32(e, 16) == 0x80000004;
            ContinueDebugEvent(Marshal.ReadInt32(e, 4), tid, own ? 0x00010002 : 0x80010001);
        }
        DebugActiveProcessStop(pid); CloseHandle(process); Marshal.FreeHGlobal(e); Marshal.FreeHGlobal(raw);
    }
    static void Context(int tid, IntPtr c, Action change) {
        var t = OpenThread(0x1F03FF, false, tid); Marshal.WriteInt32(c, 0x30, 0x100001);
        if (GetThreadContext(t, c)) { change(); SetThreadContext(t, c); } CloseHandle(t);
    }
    static double At(List<double> sorted, double p) { return sorted.Count == 0 ? -1 : Math.Round(sorted[Math.Max(0, (int)Math.Ceiling(sorted.Count * p) - 1)], 1); }
    static string Spread(List<double> v) { v.Sort(); return At(v, 0.5) + " / " + At(v, 0.95) + " / " + At(v, 1); }
    /// Repeats an input every `every` milliseconds (none when empty) for `length` ms while noting frames. Says how many frames
    /// were shown, then median / 95 % / worst of: the time between two frames, the time from an input to the next frame;
    /// then the processor time of a frame and the share of one core.
    public static string Frames(string input, int every, int length) {
        Trace(); var process = Process.GetProcessById(pid); var sent = new List<long>();
        var cpu = process.TotalProcessorTime; var clock = Stopwatch.StartNew(); double next = 0; int i = 0; var inputs = input.Split('|');
        while (clock.ElapsedMilliseconds < length) {
            if (input != "" && clock.Elapsed.TotalMilliseconds >= next) { var one = inputs[i++ % inputs.Length]; On(() => { sent.Add(Stopwatch.GetTimestamp()); Input(one); return 0; }); next += every; }
            Thread.Sleep(1);
        }
        process.Refresh(); var used = (process.TotalProcessorTime - cpu).TotalMilliseconds; var spent = clock.Elapsed.TotalMilliseconds;
        Thread.Sleep(200); tracing = false; tracer.Join();
        // Two swap chains shown in one turn are one frame.
        var shown = new List<long>(); foreach (var f in frames) if (shown.Count == 0 || Ms(f - shown[shown.Count - 1]) > 1) shown.Add(f);
        var gaps = new List<double>(); for (int n = 1; n < shown.Count; n++) gaps.Add(Ms(shown[n] - shown[n - 1]));
        var waits = new List<double>(); foreach (var s in sent) { var f = shown.FindIndex(x => x > s); if (f >= 0) waits.Add(Ms(shown[f] - s)); }
        return (shown.Count * 1000 / spent).ToString("0") + " frames/s; gap " + Spread(gaps) + " ms; input to frame " + Spread(waits) + " ms; " + (used / Math.Max(1, shown.Count)).ToString("0.0") + " ms CPU/frame; " + (used / spent * 100).ToString("0.0") + " % of a core"
            + (traceFailure == null ? "" : " [" + traceFailure + "]");
    }
    static volatile bool asking; static Thread asker; static readonly List<double> answers = new List<double>();
    /// Asks the window every 20 ms whether it still answers, until Answers().
    public static void Ask() {
        answers.Clear(); asking = true;
        asker = new Thread(() => { SetThreadDesktop(desktop); IntPtr r;
            while (asking) { var t = Stopwatch.StartNew(); SendMessageTimeout(window, 0, IntPtr.Zero, IntPtr.Zero, 0, 60000, out r); answers.Add(t.Elapsed.TotalMilliseconds); Thread.Sleep(20); } }); asker.Start();
    }
    /// The longest time without an answer, and the sum of those over 100 ms.
    public static double[] Answers() { asking = false; asker.Join(); return new[] { Math.Round(answers.Max()), Math.Round(answers.Where(a => a > 100).Sum()) }; }
    /// The milliseconds until the process rests: under 5 % of a core for two seconds.
    public static double Rest(int timeout) {
        var p = Process.GetProcessById(pid); var clock = Stopwatch.StartNew(); double busy = 0;
        while (clock.ElapsedMilliseconds < timeout && clock.Elapsed.TotalMilliseconds - busy < 2000) {
            var a = p.TotalProcessorTime; var t = clock.Elapsed.TotalMilliseconds; Thread.Sleep(250); p.Refresh();
            if ((p.TotalProcessorTime - a).TotalMilliseconds > 0.05 * (clock.Elapsed.TotalMilliseconds - t)) busy = clock.Elapsed.TotalMilliseconds;
        }
        return Math.Round(busy);
    }
    public static double Cpu(int length) { var p = Process.GetProcessById(pid); var a = p.TotalProcessorTime; var t = Stopwatch.StartNew(); Thread.Sleep(length); p.Refresh(); return Math.Round((p.TotalProcessorTime - a).TotalMilliseconds / t.Elapsed.TotalMilliseconds * 100, 2); }
}
