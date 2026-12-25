# For e2e.mjs keys: brings the session window of the given process to the
# front and presses system shortcuts there. Touches no other window. Prints the front window before and after.
param([int]$ProcId, [string]$Only)
Add-Type @'
using System; using System.Text; using System.Threading; using System.Runtime.InteropServices;
public static class K {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, UIntPtr e);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint c, uint t);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  delegate bool Each(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr p);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool on);
  [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  static IntPtr win;
  public static bool IsFront() { return win != IntPtr.Zero && GetForegroundWindow() == win; }
  public static bool Raise(int pid) {
    EnumWindows((h, p) => { int o; GetWindowThreadProcessId(h, out o); var s = new StringBuilder(200); GetWindowText(h, s, 200); if (o == pid && s.ToString().EndsWith(" - MLV Share")) win = h; return true; }, IntPtr.Zero);
    if (win == IntPtr.Zero) { Console.WriteLine("no window"); return false; }
    int none; uint mine = GetCurrentThreadId(), theirs = GetWindowThreadProcessId(GetForegroundWindow(), out none);
    AttachThreadInput(mine, theirs, true);
    BringWindowToTop(win); SetForegroundWindow(win);
    AttachThreadInput(mine, theirs, false);
    Thread.Sleep(400);
    return IsFront();
  }
  public static string Front() { var s = new StringBuilder(200); GetWindowText(GetForegroundWindow(), s, 200); return s.ToString(); }
  static void Key(int vk, bool up) { if (!up && !IsFront()) throw new Exception("lost the front"); bool ext = vk == 0x5B || vk == 0xA5; keybd_event((byte)vk, (byte)MapVirtualKey((uint)vk, 0), (ext ? 1u : 0u) | (up ? 2u : 0u), UIntPtr.Zero); Thread.Sleep(25); }
  public static void Press(params int[] k) { foreach (var c in k) Key(c, false); for (int i = k.Length - 1; i >= 0; i--) Key(k[i], true); Thread.Sleep(120); }
}
'@
[void][K]::SetProcessDPIAware()
if (-not [K]::Raise($ProcId)) { "could not raise the session window"; exit }
$a = [K]::Front()
[K]::Press(0x7C)                 # F13, which the page itself never sends
if (-not $Only) {
  [K]::Press(0x5B, 0x44)         # Win+D
  [K]::Press(0xA4, 0x09)         # Alt+Tab
  [K]::Press(0xA2, 0x1B)         # Ctrl+Esc
  [K]::Press(0xA5, 0x51)         # AltGr+Q
  [K]::Press(0x5B, 0x4C)         # Win+L
  [K]::Press(0x14); [K]::Press(0x14)  # Caps Lock on and off
}
Start-Sleep -Milliseconds 300
"front: $a -> $([K]::Front())"
