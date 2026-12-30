# Diagnostic: print the Explorer desktop window hierarchy, optionally after asking
# Explorer to spawn the WorkerW wallpaper layer (message 0x052C).
param([switch]$SpawnWorker)
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class W {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumProc p, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessageTimeout(IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static string Cls(IntPtr h) { var s = new StringBuilder(256); GetClassName(h, s, 256); return s.ToString(); }
  public static string Txt(IntPtr h) { var s = new StringBuilder(256); GetWindowText(h, s, 256); return s.ToString(); }
  public static void Dump(IntPtr h, int depth, int maxDepth) {
    RECT r; GetWindowRect(h, out r);
    Console.WriteLine(new string(' ', depth*2) + Cls(h) + " '" + Txt(h) + "' vis=" + IsWindowVisible(h) + " [" + r.L + "," + r.T + " " + r.R + "x" + r.B + "] hwnd=0x" + h.ToString("X"));
    if (depth < maxDepth) EnumChildWindows(h, (c, l) => { Dump(c, depth+1, maxDepth); return true; }, IntPtr.Zero);
  }
  public static void Main(string[] args) {
    bool spawn = args.Length > 0 && args[0] == "spawn";
    if (spawn) {
      IntPtr progman = FindWindow("Progman", null);
      IntPtr res;
      SendMessageTimeout(progman, 0x052C, new IntPtr(0xD), new IntPtr(0x1), 0, 2000, out res);
      SendMessageTimeout(progman, 0x052C, IntPtr.Zero, IntPtr.Zero, 0, 2000, out res);
      System.Threading.Thread.Sleep(700);
      Console.WriteLine("after 0x052C:");
    }
    Console.WriteLine("top-level z-order (Progman/WorkerW):");
    EnumWindows((h, l) => {
      string c = Cls(h);
      if (c == "Progman" || c == "WorkerW") Dump(h, 0, 2);
      return true;
    }, IntPtr.Zero);
  }
}
"@
if ($SpawnWorker) { [W]::Main(@("spawn")) } else { [W]::Main(@()) }
