# Exercise Launchpad and the widget gallery using the live Win32 hit targets.
[CmdletBinding()]
param([string]$Executable)

$ErrorActionPreference = 'Stop'
if (-not $Executable) { $Executable = Join-Path $PSScriptRoot '..\target\release\laminar.exe' }
$exe = (Resolve-Path -LiteralPath $Executable).Path
. (Join-Path $PSScriptRoot 'windows-test-driver.ps1')

function Get-Targets {
    $log = Get-Content -LiteralPath $trace -Encoding utf8
    for ($start = $log.Count - 1; $start -ge 0; $start--) {
        if ($log[$start] -match 'launchpad targets$') { break }
    }
    if ($start -lt 0 -or $start -eq $log.Count - 1) { return }
    foreach ($line in $log[($start + 1)..($log.Count - 1)]) {
        if ($line -match 'launchpad target: (.+) \((-?\d+), (-?\d+)\)$') {
            [pscustomobject]@{ Action = $Matches[1]; X = [int]$Matches[2]; Y = [int]$Matches[3] }
        }
    }
}

function Wait-Target([string]$Pattern) {
    $deadline = [DateTime]::UtcNow.AddSeconds(8)
    do {
        $target = Get-Targets | Where-Object Action -match $Pattern | Select-Object -First 1
        if ($target) { return $target }
        Start-Sleep -Milliseconds 50
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Launchpad action matching $Pattern did not appear."
}

function Click-Target([string]$Action) {
    $target = Wait-Target ('^' + [regex]::Escape($Action) + '$')
    $point = [IntPtr](($target.Y -shl 16) -bor $target.X)
    [void][DesktopCheck]::PostMessage($launchpad, 0x201, [IntPtr]1, $point)
    [void][DesktopCheck]::PostMessage($launchpad, 0x202, [IntPtr]::Zero, $point)
}

function Send-Key([IntPtr]$Window, [int]$Key) {
    if (-not [DesktopCheck]::PostMessage($Window, 0x100, [IntPtr]$Key, [IntPtr]::Zero)) { throw 'Could not send a Launchpad key.' }
}

$qa = Join-Path (Join-Path $PSScriptRoot '..\target') ('launchpad-smoke-' + [guid]::NewGuid().ToString('n'))
New-Item -ItemType Directory -Path (Join-Path $qa 'Laminar') | Out-Null
$qa = (Resolve-Path -LiteralPath $qa).Path
$prefs = Join-Path $qa 'Laminar\config.json'
$trace = Join-Path $qa 'launchpad.log'
@{ magnify = $false; pins = @(); launchpad_widgets = @('clock', 'audio-output', 'microphone'); right_widgets = @() } |
    ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $prefs -Encoding utf8
$cursor = New-Object DesktopCheck+Point
[void][DesktopCheck]::SetThreadDpiAwarenessContext([IntPtr](-4))
[void][DesktopCheck]::GetCursorPos([ref]$cursor)
$oldAppData = $env:APPDATA
$oldTrace = $env:LAMINAR_TRACE
$oldTestCtl = $env:LAMINAR_TESTCTL
try {
    $env:APPDATA = $qa
    $env:LAMINAR_TRACE = '1'
    $env:LAMINAR_TESTCTL = '1'
    $app = Start-Process -FilePath $exe -ArgumentList '--demo', 'launchpad', '--exit-after', '75' -RedirectStandardError $trace -PassThru
} finally {
    $env:APPDATA = $oldAppData
    $env:LAMINAR_TRACE = $oldTrace
    $env:LAMINAR_TESTCTL = $oldTestCtl
}
try {
    Assert-Eventually { [DesktopCheck]::Visible($app.Id, 'LaminarPopup') -ne [IntPtr]::Zero -and @(Get-Targets).Count -gt 0 } 'Launchpad did not start.'
    $launchpad = [DesktopCheck]::Visible($app.Id, 'LaminarPopup')
    if (@(Get-Targets | Where-Object Action -eq 'WidgetColumn(1)').Count -gt 0) {
        Click-Target 'WidgetColumn(1)'
        Assert-Eventually { @(Get-Targets | Where-Object Action -eq 'AddWidgets').Count -eq 0 } 'The Controls tab did not replace the Widgets tab.'
        Click-Target 'WidgetColumn(0)'
        'Compact Widgets and Controls tabs passed.'
    }
    Click-Target 'AddWidgets'
    Assert-Eventually { @(Get-Targets | Where-Object Action -like 'GalleryCat(*)').Count -gt 0 } 'The widget gallery did not open.'
    $before = (Get-FileHash -LiteralPath $prefs).Hash
    Send-Key $launchpad 13
    Start-Sleep -Milliseconds 250
    if ((Get-FileHash -LiteralPath $prefs).Hash -ne $before) { throw 'Enter activated an unselected gallery item.' }

    $choice = Wait-Target '^AddWidget\("[^"]+", true\)$'
    $widget = ([regex]::Match($choice.Action, '^AddWidget\("([^"]+)"')).Groups[1].Value
    Click-Target $choice.Action
    Assert-Eventually {
        $config = Get-Content -LiteralPath $prefs -Raw | ConvertFrom-Json
        @($config.pins | Where-Object widget -eq $widget).Count -eq 1
    } 'The gallery button did not pin the widget.'
    Send-Key $launchpad 27
    Click-Target 'OpenSettings'
    Assert-Eventually { Select-String -LiteralPath $trace -SimpleMatch 'launchpad action OpenSettings' } 'The Settings action was not dispatched.'
    Send-Key $launchpad 27
    Click-Target 'Power'
    Assert-Eventually {
        $popup = [DesktopCheck]::Visible($app.Id, 'LaminarPopup')
        $popup -ne [IntPtr]::Zero -and $popup -ne $launchpad
    } 'The power menu did not open.'
    Send-Key ([DesktopCheck]::Visible($app.Id, 'LaminarPopup')) 27
    Assert-Eventually { [DesktopCheck]::Visible($app.Id, 'LaminarPopup') -eq $launchpad } 'Escape did not return to Launchpad.'
    if (Select-String -LiteralPath $trace -Pattern 'launchpad render failed|widget surface failed') { throw 'Launchpad logged a render error.' }
    'Launchpad gallery, Add to Dock, Enter safety, Settings, and Power menu passed.'
} catch {
    Get-Content -LiteralPath $trace -Tail 24
    throw
} finally {
    $dock = [DesktopCheck]::Visible($app.Id, 'LaminarDock')
    if ($dock -ne [IntPtr]::Zero) { [void][DesktopCheck]::PostMessage($dock, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
    if (-not $app.WaitForExit(5000)) { Stop-Process -InputObject $app }
    [void][DesktopCheck]::SetCursorPos($cursor.X, $cursor.Y)
}
