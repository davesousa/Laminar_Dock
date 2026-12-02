# Test native dock menus and the actions they invoke in a scratch desktop session.
[CmdletBinding()]
param([string]$Executable)

$ErrorActionPreference = 'Stop'
if (-not $Executable) { $Executable = Join-Path $PSScriptRoot '..\target\release\laminar.exe' }
$exe = (Resolve-Path -LiteralPath $Executable).Path
. (Join-Path $PSScriptRoot 'windows-test-driver.ps1')

function Get-FixtureWindows {
    Get-Process dock-test-window -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $fixture }
}

function Get-DockPoint([string]$Key) {
    $entry = [regex]::Matches([string](Get-Content -LiteralPath $trace -Raw), ('item \d+ at \((-?\d+), (-?\d+)\) \S+ ' + [regex]::Escape($Key) + '\s*$'), 'Multiline, IgnoreCase') |
        Select-Object -Last 1
    if (-not $entry) { throw "Could not locate $Key on the dock." }
    return @([int]$entry.Groups[1].Value, [int]$entry.Groups[2].Value)
}

function Get-MenuTrace {
    Select-String -LiteralPath $trace -SimpleMatch 'dock menu: ' -Encoding utf8
}

function Open-DockMenu([int]$X, [int]$Y) {
    $before = @(Get-MenuTrace).Count
    Click-Window $X $Y $dock $true
    Assert-Eventually { @(Get-MenuTrace).Count -gt $before -and (Get-VisiblePopup) -ne [IntPtr]::Zero } 'Dock menu did not open.'
    $line = (Get-MenuTrace | Select-Object -Last 1).Line
    return ($line.Substring($line.IndexOf('dock menu: ') + 'dock menu: '.Length) | ConvertFrom-Json)
}

function Get-VisiblePopup {
    [DesktopCheck]::Visible($app.Id, 'LaminarPopup')
}

function Send-Key([IntPtr]$Window, [int]$Key) {
    if (-not [DesktopCheck]::PostMessage($Window, 0x100, [IntPtr]$Key, [IntPtr]::Zero)) { throw 'Could not drive the menu.' }
}

function Select-Entry([string[]]$Entries, [string]$Name) {
    $index = [array]::IndexOf($Entries, $Name)
    if ($index -lt 0) { throw "Missing menu entry $Name. Saw $($Entries -join ', ')." }
    $popup = Get-VisiblePopup
    Send-Key $popup 36 # Home goes to the first enabled row.
    for ($k = 0; $k -lt $index; $k++) { Send-Key $popup 40 }
    Send-Key $popup 13
}

function Dismiss-Menu {
    Send-Key (Get-VisiblePopup) 27
    Assert-Eventually { (Get-VisiblePopup) -eq [IntPtr]::Zero } 'Escape did not dismiss the menu.'
}

function Read-Prefs {
    Get-Content -LiteralPath $prefs -Raw | ConvertFrom-Json
}

$qa = Join-Path (Join-Path $PSScriptRoot '..\target') ('dock-menu-smoke-' + [guid]::NewGuid().ToString('n'))
$settings = Join-Path $qa 'Laminar'
New-Item -ItemType Directory -Path $settings | Out-Null
$qa = (Resolve-Path -LiteralPath $qa).Path
$prefs = Join-Path $qa 'Laminar\config.json'
$trace = Join-Path $qa 'dock.log'
$fixture = Join-Path $qa 'dock-test-window.exe'
$dock = [IntPtr]::Zero
$dockSettings = 'Dock Settings' + [char]0x2026
Add-Type -ReferencedAssemblies System.Windows.Forms -OutputAssembly $fixture -OutputType WindowsApplication -TypeDefinition @'
using System;
using System.IO;
using System.Diagnostics;
using System.Windows.Forms;
public static class DockTestWindow {
    [STAThread]
    public static void Main() {
        var window = new Form { Text = "Laminar dock test window" };
        window.Shown += delegate { File.WriteAllText(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, Process.GetCurrentProcess().Id + ".open"), "shown"); };
        Application.Run(window);
    }
}
'@
$stackApp = "$env:WINDIR\System32\notepad.exe"
@{
    magnify = $false
    pins = @($fixture, '|', @{stack = 'QA Stack'; apps = @($stackApp, "$env:WINDIR\explorer.exe") }, @{widget = 'clock'; size = 'medium'})
} | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $prefs -Encoding utf8
$cursor = New-Object DesktopCheck+Point
[void][DesktopCheck]::GetCursorPos([ref]$cursor)
[void][DesktopCheck]::SetThreadDpiAwarenessContext([IntPtr](-4))
$oldAppData = $env:APPDATA
$oldTrace = $env:LAMINAR_TRACE
$oldTestCtl = $env:LAMINAR_TESTCTL
try {
    $env:APPDATA = $qa
    $env:LAMINAR_TRACE = '1'
    $env:LAMINAR_TESTCTL = '1'
    $app = Start-Process -FilePath $exe -ArgumentList '--demo', 'none', '--exit-after', '75' -RedirectStandardError $trace -PassThru
} finally {
    $env:APPDATA = $oldAppData
    $env:LAMINAR_TRACE = $oldTrace
    $env:LAMINAR_TESTCTL = $oldTestCtl
}
try {
    Assert-Eventually { [DesktopCheck]::Visible($app.Id, 'LaminarDock') -ne [IntPtr]::Zero -and (Select-String -LiteralPath $trace -SimpleMatch 'file drop target registered') } 'The test dock did not start.'
    $dock = [DesktopCheck]::Visible($app.Id, 'LaminarDock')
    $scale = [DesktopCheck]::GetDpiForWindow($dock) / 96.0

    $p = Get-DockPoint $fixture
    $entries = @(Open-DockMenu $p[0] $p[1])
    if ('Quit Laminar' -in $entries -or $dockSettings -in $entries -or 'Unpin from Dock' -notin $entries) { throw 'App menu crossed into dock-wide actions.' }
    Select-Entry $entries 'Open'
    Assert-Eventually { @(Get-ChildItem -LiteralPath $qa -Filter '*.open').Count -eq 1 } 'Open did not show the fixture window.'

    $p = Get-DockPoint $fixture
    $bounds = Get-Bounds $dock
    $client = [IntPtr]((($p[1] - $bounds.Top) -shl 16) -bor ($p[0] - $bounds.Left))
    [void][DesktopCheck]::PostMessage($dock, 0x201, [IntPtr]5, $client)
    [void][DesktopCheck]::PostMessage($dock, 0x202, [IntPtr]4, $client) # MK_SHIFT
    Assert-Eventually { @(Get-FixtureWindows).Count -eq 2 } 'Shift+Click did not open a second window.'
    Start-Sleep -Milliseconds 400
    $p = Get-DockPoint $fixture
    $entries = @(Open-DockMenu $p[0] $p[1])
    Select-Entry $entries 'Close All 2 Windows'
    Assert-Eventually { @(Get-FixtureWindows).Count -eq 0 } 'Close All did not close the fixture windows.'

    $p = Get-DockPoint '::launch'
    $entries = @(Open-DockMenu $p[0] $p[1])
    if ('Quit Laminar' -notin $entries -or $dockSettings -notin $entries -or 'Windows Settings' -notin $entries) { throw 'Start menu lost its dock or Windows actions.' }
    Dismiss-Menu
    $entries = @(Open-DockMenu ($p[0] - [int](36 * $scale)) $p[1])
    if ('Quit Laminar' -notin $entries -or $dockSettings -notin $entries -or 'Windows Settings' -in $entries) { throw 'Empty shelf menu must show dock actions.' }
    Dismiss-Menu

    $p = Get-DockPoint '::widget3:clock:m'
    $entries = @(Open-DockMenu $p[0] $p[1])
    if ('Quit Laminar' -in $entries) { throw 'Widget context contains Quit Laminar.' }
    Select-Entry $entries 'Large'
    Assert-Eventually { @( (Read-Prefs).pins | Where-Object { $_.widget -eq 'clock' -and $_.size -eq 'large' } ).Count -eq 1 } 'Resize did not persist the new size.'
    $p = Get-DockPoint '::widget3:clock:l'
    $entries = @(Open-DockMenu $p[0] $p[1])
    Select-Entry $entries 'Remove from Dock'
    Assert-Eventually { @( (Read-Prefs).pins | Where-Object { $_.widget -eq 'clock' } ).Count -eq 0 } 'The widget was not removed.'

    $p = Get-DockPoint '::stack2'
    $entries = @(Open-DockMenu $p[0] $p[1])
    if ('Quit Laminar' -in $entries) { throw 'Stack context contains Quit Laminar.' }
    $menu = Get-VisiblePopup
    Select-Entry $entries 'Open'
    Assert-Eventually { $popup = Get-VisiblePopup; $popup -ne [IntPtr]::Zero -and $popup -ne $menu } 'The stack did not open.'
    $stack = Get-VisiblePopup
    $rect = Get-Bounds $stack
    $x = [int](($rect.Left + $rect.Right) / 2 - 46 * $scale)
    $y = $rect.Top + [int](130 * $scale)
    Click-Window $x $y $stack $true
    Assert-Eventually { [DesktopCheck]::Visible($app.Id, 'LaminarPopup') -eq $menu } 'The stack app menu did not open.'
    Select-Entry @('Open', 'Move to Dock', 'Remove from Stack') 'Move to Dock'
    Assert-Eventually {
        $pins = (Read-Prefs).pins
        $pins[2].apps.Count -eq 1 -and $pins[3] -eq $stackApp
    } 'Move to Dock did not extract the app into the dock.'
    'Dock menu scope, app open and close, Shift+Click, widget resize and remove, and stack extraction passed.'
} catch {
    Get-Content -LiteralPath $trace -Tail 20
    throw
} finally {
    if ($dock -eq [IntPtr]::Zero) { $dock = [DesktopCheck]::Visible($app.Id, 'LaminarDock') }
    if ($dock -ne [IntPtr]::Zero) { [void][DesktopCheck]::PostMessage($dock, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
    if (-not $app.WaitForExit(5000)) { Stop-Process -InputObject $app }
    foreach ($fixtureProcess in Get-FixtureWindows) { Stop-Process -InputObject $fixtureProcess }
    [void][DesktopCheck]::SetCursorPos($cursor.X, $cursor.Y)
}
