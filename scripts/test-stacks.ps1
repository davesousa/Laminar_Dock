# Exercise native mouse handling in an unlocked Windows desktop with scratch settings.
[CmdletBinding()]
param(
    [string]$Executable,
    [ValidateRange(1, 30)]
    [int]$Rounds = 4
)
$ErrorActionPreference = 'Stop'
if (-not $Executable) { $Executable = Join-Path $PSScriptRoot '..\target\release\laminar.exe' }
$exe = (Resolve-Path -LiteralPath $Executable).Path
. (Join-Path $PSScriptRoot 'windows-test-driver.ps1')

function Get-Popup {
    return [DesktopCheck]::Visible($app.Id, 'LaminarPopup')
}

function Click-Stack([int]$Index) {
    # The dock recenters when another application opens or closes. Use the last
    # position the running dock wrote, rather than remembering a startup position.
    $pattern = 'item \d+ at \((-?\d+), (-?\d+)\) Stack ::stack' + $Index + '\b'
    $entry = [regex]::Matches((Get-Content -LiteralPath $trace -Raw), $pattern) | Select-Object -Last 1
    if (-not $entry) { throw "The dock did not report a position for stack $Index." }
    $x = [int]$entry.Groups[1].Value
    Click-Window $x ([int]$entry.Groups[2].Value) $dock
    return $x
}

$cursor = New-Object DesktopCheck+Point
[void][DesktopCheck]::GetCursorPos([ref]$cursor)
[void][DesktopCheck]::SetThreadDpiAwarenessContext([IntPtr](-4))
$testDir = Join-Path (Join-Path $PSScriptRoot '..\target') ('stack-smoke-' + [guid]::NewGuid().ToString('n'))
$settings = Join-Path $testDir 'Laminar'
New-Item -ItemType Directory -Path $settings | Out-Null
$settingsFile = Join-Path $settings 'config.json'
$iconSize = 54
$iconSpacing = 8
$config = @{
    magnify = $false
    icon_size = $iconSize
    icon_spacing = $iconSpacing
    pins = @(
        @{ stack = 'QA One'; apps = @("$env:WINDIR\explorer.exe", "$env:WINDIR\System32\notepad.exe") }
        @{ stack = 'QA Second'; apps = @("$env:WINDIR\System32\cmd.exe", "$env:WINDIR\System32\mspaint.exe") }
    )
}

$form = New-Object ClickTarget
$form.TopMost = $true
$form.FormBorderStyle = 'None'
$form.StartPosition = 'Manual'
$form.Bounds = New-Object Drawing.Rectangle(40, 40, 140, 90)
$form.Show()
try {
    for ($i = 0; $i -lt $Rounds; $i++) {
        $config | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $settingsFile -Encoding UTF8
        $previous = $env:APPDATA
        $previousTrace = $env:LAMINAR_TRACE
        $trace = Join-Path $testDir "dock-$i.log"
        try {
            $env:APPDATA = $testDir
            $env:LAMINAR_TRACE = '1'
            $app = Start-Process -FilePath $exe -ArgumentList '--demo', 'stack' -RedirectStandardError $trace -PassThru
        } finally {
            $env:APPDATA = $previous
            $env:LAMINAR_TRACE = $previousTrace
        }
        try {
            Assert-Eventually { (Get-Popup) -ne [IntPtr]::Zero } 'The demo stack did not open.'
            $dock = [DesktopCheck]::Visible($app.Id, 'LaminarDock')
            $scale = [DesktopCheck]::GetDpiForWindow($dock) / 96.0

            $right = $i % 2 -eq 1
            $before = $form.Clicks
            Click-Window 95 75 $form.Handle $right
            Assert-Eventually { $form.Clicks -eq $before + 1 } "The outside click did not reach its destination (round $($i + 1))."
            Assert-Eventually { (Get-Popup) -eq [IntPtr]::Zero } "The outside click did not dismiss the stack (round $($i + 1))."

            $null = Click-Stack 0
            Assert-Eventually { (Get-Popup) -ne [IntPtr]::Zero } 'The first stack did not reopen.'
            $secondX = Click-Stack 1
            Assert-Eventually {
                $current = Get-Popup
                if ($current -eq [IntPtr]::Zero) { return $false }
                $bounds = Get-Bounds $current
                [math]::Abs(($bounds.Left + $bounds.Right) / 2 - $secondX) -le 2
            } 'One click must switch to the second stack.'

            $null = Click-Stack 1
            Assert-Eventually { (Get-Popup) -eq [IntPtr]::Zero } 'Clicking the open stack icon must close it.'
            $null = Click-Stack 0
            Assert-Eventually { (Get-Popup) -ne [IntPtr]::Zero } 'The first stack did not reopen for the margin check.'
            $popup = Get-Popup
            $bounds = Get-Bounds $popup
            Click-Window ($bounds.Left + 2) ($bounds.Top + 2) $popup
            Assert-Eventually { (Get-Popup) -eq [IntPtr]::Zero } 'A click in the shadow margin must dismiss the stack.'

            $null = Click-Stack 0
            Assert-Eventually { (Get-Popup) -ne [IntPtr]::Zero } 'The first stack did not reopen for rename.'
            $popup = Get-Popup
            $bounds = Get-Bounds $popup
            # The fixture has a two-column, 240-DIP stack panel with a title in its header.
            Click-Window ($bounds.Left + [int](50 * $scale)) ($bounds.Top + [int](55 * $scale)) $popup
            Start-Sleep -Milliseconds 100
            foreach ($letter in 'Renamed'.ToCharArray()) {
                [void][DesktopCheck]::PostMessage($popup, 0x102, [IntPtr]([int]$letter), [IntPtr]::Zero)
            }
            $before = $form.Clicks
            Click-Window 95 75 $form.Handle
            Assert-Eventually {
                $saved = Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json
                $form.Clicks -eq $before + 1 -and (Get-Popup) -eq [IntPtr]::Zero -and $saved.pins[0].stack -eq 'Renamed'
            } 'Clicking away during rename must close the stack and save the new title.'

            $null = Click-Stack 0
            Assert-Eventually { (Get-Popup) -ne [IntPtr]::Zero } 'The first stack did not reopen for drag reorder.'
            $popup = Get-Popup
            $bounds = Get-Bounds $popup
            $center = [int](($bounds.Left + $bounds.Right) / 2)
            $cellOffset = [int](46 * $scale)
            $cellY = $bounds.Top + [int](130 * $scale)
            Assert-WindowAt ($center - $cellOffset) $cellY $popup
            Assert-WindowAt ($center + $cellOffset) $cellY $popup
            [DesktopCheck]::Drag(($center - $cellOffset), $cellY, ($center + $cellOffset))
            Assert-Eventually {
                $saved = Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json
                (Get-Popup) -eq $popup -and $saved.pins[0].apps[0] -eq $config.pins[0].apps[1]
            } 'Dragging to the second cell must save the new order and leave the stack open.'

            [void][DesktopCheck]::PostMessage($popup, 0x100, [IntPtr]27, [IntPtr]::Zero)
            Assert-Eventually { (Get-Popup) -eq [IntPtr]::Zero } 'Escape must close the stack.'

            "Stack smoke round $($i + 1) passed."
        } finally {
            $dock = [DesktopCheck]::Visible($app.Id, 'LaminarDock')
            if ($dock -ne [IntPtr]::Zero) { [void][DesktopCheck]::PostMessage($dock, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
            if (-not $app.WaitForExit(3000)) { Stop-Process -InputObject $app }
        }
    }
} finally {
    $form.Dispose()
    [void][DesktopCheck]::SetCursorPos($cursor.X, $cursor.Y)
}
