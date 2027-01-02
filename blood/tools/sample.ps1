# Where a process spends its processor time, by function, without administrator rights: its busy threads are suspended for
# an instant, many times a second, and their stacks read. Needs the .pdb beside the program (`blood build --symbols`).
# A thread back asleep when it is read counts under the wait it sleeps in: -Busy reads without pause (one core goes to it) and
# leaves the waits out, for the shares of what runs.
# Usage: pwsh -NoProfile -File blood\tools\sample.ps1 <pid> [-Seconds 30] [-Top 40] [-Busy] [-Out FILE]
param([Parameter(Mandatory)] [int] $Id, [int] $Seconds = 30, [int] $Top = 40, [string] $Out, [switch] $Busy)
Add-Type -TypeDefinition @"
using System; using System.Collections.Generic; using System.Diagnostics; using System.Linq; using System.Runtime.InteropServices; using System.Text;
public static class Sampler {
  [DllImport("kernel32")] static extern IntPtr OpenProcess(uint a, bool i, int id);
  [DllImport("kernel32")] static extern IntPtr OpenThread(uint a, bool i, int id);
  [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32")] static extern int SuspendThread(IntPtr h);
  [DllImport("kernel32")] static extern int ResumeThread(IntPtr h);
  [DllImport("kernel32")] static extern bool GetThreadContext(IntPtr h, IntPtr c);
  [DllImport("kernel32")] static extern bool QueryThreadCycleTime(IntPtr h, out ulong c);
  [DllImport("dbghelp", CharSet = CharSet.Unicode)] static extern bool SymInitializeW(IntPtr p, string path, bool invade);
  [DllImport("dbghelp")] static extern uint SymSetOptions(uint o);
  [DllImport("dbghelp")] static extern bool SymFromAddr(IntPtr p, ulong a, out ulong d, IntPtr s);
  [DllImport("dbghelp")] static extern bool StackWalk64(uint m, IntPtr p, IntPtr t, IntPtr f, IntPtr c, IntPtr r, IntPtr fta, IntPtr gmb, IntPtr tr);
  [DllImport("kernel32")] static extern IntPtr GetModuleHandleW([MarshalAs(UnmanagedType.LPWStr)] string n);
  [DllImport("kernel32")] static extern IntPtr GetProcAddress(IntPtr m, string n);
  public static string Run(int pid, int seconds, int top, bool busy) { var program = Process.GetProcessById(pid).MainModule.FileName;
    var p = OpenProcess(0x1FFFFF, false, pid); SymSetOptions(0x2 | 0x4); // UNDNAME, DEFERRED_LOADS
    if (!SymInitializeW(p, System.IO.Path.GetDirectoryName(program), true)) return "no symbols: " + Marshal.GetLastWin32Error();
    var dbg = GetModuleHandleW("dbghelp.dll"); var fta = GetProcAddress(dbg, "SymFunctionTableAccess64"); var gmb = GetProcAddress(dbg, "SymGetModuleBase64");
    var raw = Marshal.AllocHGlobal(1232 + 16); var ctx = new IntPtr((raw.ToInt64() + 15) & ~15L); var frame = Marshal.AllocHGlobal(264); var sym = Marshal.AllocHGlobal(88 + 2048);
    var names = new Dictionary<ulong, string>();
    Func<ulong, string> name = a => { string s; if (names.TryGetValue(a, out s)) return s; Marshal.WriteInt32(sym, 0, 88); Marshal.WriteInt32(sym, 80, 1000); ulong d; s = SymFromAddr(p, a, out d, sym) ? Marshal.PtrToStringAnsi(new IntPtr(sym.ToInt64() + 84)) : "0x" + a.ToString("x"); return names[a] = s; };
    var cycles = new Dictionary<int, ulong>(); var handles = new Dictionary<int, IntPtr>();
    var self = new Dictionary<string, double>(); var whole = new Dictionary<string, double>(); var stacks = new Dictionary<string, double>(); double total = 0; int shots = 0;
    var watch = Stopwatch.StartNew(); var proc = Process.GetProcessById(pid); long listed = -1000; var cpu = proc.TotalProcessorTime;
    while (watch.ElapsedMilliseconds < seconds * 1000L) {
      if (watch.ElapsedMilliseconds - listed > 500) { proc.Refresh(); foreach (ProcessThread t in proc.Threads) if (!handles.ContainsKey(t.Id)) handles[t.Id] = OpenThread(0x5A, false, t.Id); listed = watch.ElapsedMilliseconds; }
      foreach (var t in handles) {
        ulong now; if (!QueryThreadCycleTime(t.Value, out now)) continue; ulong old; bool known = cycles.TryGetValue(t.Key, out old); cycles[t.Key] = now;
        if (!known || now - old < 20000) continue; double w = now - old;
        var addresses = new List<ulong>();
        if (SuspendThread(t.Value) < 0) continue;
        try {
          for (int i = 0; i < 1232; i += 8) Marshal.WriteInt64(ctx, i, 0); Marshal.WriteInt32(ctx, 0x30, 0x10000B);
          if (GetThreadContext(t.Value, ctx)) {
            for (int i = 0; i < 264; i += 8) Marshal.WriteInt64(frame, i, 0);
            int[] at = { 0, 32, 48 }, reg = { 0xF8, 0xA0, 0x98 }; for (int i = 0; i < 3; i++) { Marshal.WriteInt64(frame, at[i], Marshal.ReadInt64(ctx, reg[i])); Marshal.WriteInt32(frame, at[i] + 12, 3); }
            for (int i = 0; i < 64 && StackWalk64(0x8664, p, t.Value, frame, ctx, IntPtr.Zero, fta, gmb, IntPtr.Zero); i++) { var a = (ulong)Marshal.ReadInt64(frame, 0); if (a == 0) break; addresses.Add(i == 0 ? a : a - 1); }
          }
        } finally { ResumeThread(t.Value); }
        if (addresses.Count == 0) continue; var stack = addresses.Select(name).ToList(); if (busy && stack[0].Contains("WaitFor")) continue; total += w; shots++;
        Action<Dictionary<string, double>, string> add = (d, k) => { double v; d.TryGetValue(k, out v); d[k] = v + w; };
        add(self, stack[0]); foreach (var n in stack.Distinct()) add(whole, n); add(stacks, string.Join(" < ", stack.Take(14)));
      }
      if (busy) System.Threading.Thread.Yield(); else System.Threading.Thread.Sleep(1);
    }
    proc.Refresh(); var text = new StringBuilder("processor " + (proc.TotalProcessorTime - cpu).TotalMilliseconds + " ms in " + seconds + " s, " + shots + " samples\n");
    Action<string, Dictionary<string, double>, int> show = (title, d, n) => { text.Append("\n" + title + "\n"); foreach (var x in d.OrderByDescending(x => x.Value).Take(n)) text.Append((100 * x.Value / total).ToString("0.0").PadLeft(5) + " %  " + x.Key + "\n"); };
    show("in the function itself", self, top); show("with what it calls", whole, top * 2); show("stacks", stacks, top);
    return text.ToString();
  }
}
"@
$text = [Sampler]::Run($Id, $Seconds, $Top, $Busy)
if ($Out) { [IO.File]::WriteAllText($Out, $text) } else { $text }
