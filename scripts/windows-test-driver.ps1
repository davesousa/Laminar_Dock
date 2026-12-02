Add-Type -AssemblyName System.Windows.Forms,System.Drawing
Add-Type -ReferencedAssemblies System.Windows.Forms,System.Drawing -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;

public sealed class ClickTarget : Form
{
    public int Clicks { get; private set; }
    protected override bool ShowWithoutActivation { get { return true; } }
    protected override void WndProc(ref Message m)
    {
        if (m.Msg == 0x21) { m.Result = (IntPtr)3; return; } // MA_NOACTIVATE
        // A repeat press can arrive as a double-click on this persistent test window.
        if (m.Msg == 0x201 || m.Msg == 0x203 || m.Msg == 0x204 || m.Msg == 0x206) Clicks++;
        base.WndProc(ref m);
    }
}

public static class DesktopCheck
{
    public struct Point { public int X, Y; }
    public struct Rect { public int Left, Top, Right, Bottom; }
    private delegate bool Enumerate(IntPtr window, IntPtr state);
    [DllImport("user32.dll")] private static extern bool EnumWindows(Enumerate callback, IntPtr state);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr handle);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr handle, StringBuilder name, int size);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr handle, out uint process);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr handle, out Rect bounds);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out Point point);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr handle, uint message, IntPtr wParam, IntPtr lParam);
    private struct MouseInput { public int X, Y; public uint Data, Flags, Time; public UIntPtr Extra; }
    private struct Input { public uint Type; public MouseInput Mouse; }
    [DllImport("user32.dll")] private static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll", SetLastError = true)] private static extern uint SendInput(uint count, Input[] inputs, int size);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);

    private static Input At(int x, int y) {
        int w = GetSystemMetrics(78), h = GetSystemMetrics(79);
        return new Input { Type = 0, Mouse = new MouseInput {
            X = ((x - GetSystemMetrics(76)) * 65536 + 32768) / w,
            Y = ((y - GetSystemMetrics(77)) * 65536 + 32768) / h,
            Flags = 0xE001, // absolute, virtual desktop, no coalescing, move
            Data = 0, Time = 0, Extra = UIntPtr.Zero
        }};
    }
    private static Input Button(uint flags) { return new Input { Mouse = new MouseInput { Flags = flags } }; }
    private static void Send(params Input[] inputs) {
        if (SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(Input))) != inputs.Length)
            throw new System.ComponentModel.Win32Exception();
    }
    public static void Click(int x, int y, bool right) {
        Send(At(x, y), Button(right ? 8u : 2u), Button(right ? 16u : 4u));
    }
    public static void Drag(int x, int y, int destinationX) {
        Send(At(x, y), Button(2), At(destinationX, y), Button(4));
    }
    public static IntPtr Visible(uint process, string windowClass) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr window, IntPtr state) {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner != process || !IsWindowVisible(window)) return true;
            var name = new StringBuilder(64);
            GetClassName(window, name, name.Capacity);
            if (name.ToString() != windowClass) return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }
}
'@
function Assert-Eventually([scriptblock]$Check, [string]$Failure) {
    $deadline = [DateTime]::UtcNow.AddSeconds(8)
    do {
        [Windows.Forms.Application]::DoEvents()
        if (& $Check) { return }
        Start-Sleep -Milliseconds 40
    } while ([DateTime]::UtcNow -lt $deadline)
    throw $Failure
}

function Get-Bounds([IntPtr]$Window) {
    $bounds = New-Object DesktopCheck+Rect
    if (-not [DesktopCheck]::GetWindowRect($Window, [ref]$bounds)) { throw 'Could not get window bounds.' }
    return $bounds
}

function Assert-WindowAt([int]$X, [int]$Y, [IntPtr]$ExpectedWindow) {
    $point = New-Object DesktopCheck+Point
    $point.X = $X
    $point.Y = $Y
    if ([DesktopCheck]::WindowFromPoint($point) -ne $ExpectedWindow) {
        throw "The test window is not at ($X, $Y). Run this on an unlocked desktop."
    }
}

function Click-Window([int]$X, [int]$Y, [IntPtr]$Window, [bool]$Right = $false) {
    Assert-WindowAt $X $Y $Window
    [DesktopCheck]::Click($X, $Y, $Right)
}
