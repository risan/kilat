# Starts a program with a file and prints when its window appears, when text is visible in it,
# and what it uses a few seconds later. All processes of the program count. A run without visible text
# is a failure. -Shot saves a picture of the last run, to check that the text is the right one.
# Only processes that this script started are closed.
param([string]$Exe, [string]$Arguments = "", [string]$Shot = "", [int]$Runs = 3, [int]$Settle = 3000)

Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class Win {
    delegate bool Each(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr p);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    public static void Aware() { SetProcessDPIAware(); }
    public static IntPtr Find(HashSet<uint> pids) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, p) => {
            uint pid; GetWindowThreadProcessId(h, out pid); RECT r;
            if (pids.Contains(pid) && IsWindowVisible(h) && GetWindowRect(h, out r) && r.R - r.L > 300 && r.B - r.T > 200) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    // Text shows as many different pixels in the middle of the window.
    public static int Edges(IntPtr h) {
        RECT r; GetWindowRect(h, out r); int w = 360, t = 240, count = 0;
        using (var b = new Bitmap(w, t)) {
            using (var g = Graphics.FromImage(b)) { g.CopyFromScreen(r.L + (r.R - r.L) * 30 / 100, r.T + 110, 0, 0, new Size(w, t)); }
            for (int y = 0; y < t; y += 3) { Color last = b.GetPixel(0, y); for (int x = 1; x < w; x++) { Color c = b.GetPixel(x, y); if (Math.Abs(c.R - last.R) + Math.Abs(c.G - last.G) + Math.Abs(c.B - last.B) > 60) count++; last = c; } }
        }
        return count;
    }
    public static void Save(IntPtr h, string path) {
        RECT r; GetWindowRect(h, out r);
        using (var b = new Bitmap(r.R - r.L, r.B - r.T)) { using (var g = Graphics.FromImage(b)) { IntPtr dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); } b.Save(path); }
    }
}
"@
[Win]::Aware()

# Adds the processes that the known ones started. A child whose parent ended already still counts.
function Update-Family($ids) {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId
    do { $n = $ids.Count; foreach ($p in $all) { if ($ids.Contains($p.ParentProcessId)) { [void]$ids.Add($p.ProcessId) } } } while ($ids.Count -ne $n)
}

# The memory of all processes together, at this moment.
function Measure-Private($ids) {
    (Get-Process -Id @($ids) -ErrorAction SilentlyContinue | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
}

for ($run = 1; $run -le $Runs; $run++) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $process = if ($Arguments) { Start-Process $Exe $Arguments -PassThru } else { Start-Process $Exe -PassThru }
    $ids = [System.Collections.Generic.HashSet[uint32]]::new(); [void]$ids.Add($process.Id)
    $window = [IntPtr]::Zero; $shown = 0; $text = 0; $looked = 0; $peak = 0
    while ($watch.ElapsedMilliseconds -lt 15000 -and $text -eq 0) {
        # Some programs open their window in a second process.
        if ($window -eq [IntPtr]::Zero -and $watch.ElapsedMilliseconds - $looked -gt 1000) { Update-Family $ids; $looked = $watch.ElapsedMilliseconds }
        if ($window -eq [IntPtr]::Zero) { $window = [Win]::Find($ids); if ($window -ne [IntPtr]::Zero) { $shown = $watch.ElapsedMilliseconds } }
        elseif ([Win]::Edges($window) -gt 150) { $text = $watch.ElapsedMilliseconds }
        Start-Sleep -Milliseconds 1
    }
    if ($text -eq 0) { "{0}: FAILED, no text within 15 s" -f $run }
    # The highest sum at one moment. Before the text shows, one process alone tells its own peak.
    $end = $watch.ElapsedMilliseconds + $Settle; $looked = -1000
    while ($watch.ElapsedMilliseconds -lt $end) {
        if ($watch.ElapsedMilliseconds - $looked -gt 1000) { Update-Family $ids; $looked = $watch.ElapsedMilliseconds }
        $peak = [Math]::Max($peak, (Measure-Private $ids))
        Start-Sleep -Milliseconds 20
    }
    $family = Get-Process -Id @($ids) -ErrorAction SilentlyContinue
    if (@($family).Count -eq 1) { $peak = [Math]::Max($peak, @($family)[0].PeakPagedMemorySize64 / 1MB) }
    $before = ($family | Measure-Object CPU -Sum).Sum
    Start-Sleep -Milliseconds 3000
    $family | ForEach-Object { $_.Refresh() }
    $after = ($family | Measure-Object CPU -Sum).Sum
    $idle = ($after - $before) * 1000
    # A program that still works, for example on an index, is not measured at rest.
    $state = if ($idle -gt 300) { "STILL BUSY" } else { "at rest" }
    if ($text -ne 0) { "{0}: window {1} ms, text {2} ms, private {3:n1} MB (peak {8:n1}), working set {4:n1} MB, processes {5}, CPU to start {6:n2} s, CPU in the next 3 s {7:n0} ms, {9}" -f $run, $shown, $text,
        (($family | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB), (($family | Measure-Object WorkingSet64 -Sum).Sum / 1MB), @($family).Count, $before, $idle, $peak, $state }
    if ($Shot -and $run -eq $Runs) { [Win]::Save($window, $Shot) }
    if ($window -ne [IntPtr]::Zero) { [void][Win]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
    if (-not $process.WaitForExit(4000)) { $family | Stop-Process -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
}
