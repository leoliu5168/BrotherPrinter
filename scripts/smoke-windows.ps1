#Requires -Version 7.2
<#
.SYNOPSIS
  Starts the real exe next to the simulated printer, looks at it and measures it.
.DESCRIPTION
  Round "home": start, screenshot, memory and CPU while idle and while minimised, close.
  Round "document": the same with a PDF on the command line, to see the print preview.
  Then a few plain starts for the start-up time.
  Fails when the app crashes, shows no window, does not close, or ends with an error. Memory, CPU
  and start-up time are only reported. Writes screenshots, logs and metrics.json to -Out.
  Runs on a PC too: settings that are already there are put back afterwards.
.EXAMPLE
  cargo build --release -p printer-sim
  pwsh scripts/smoke-windows.ps1 -Exe app/src-tauri/target/release/swiftprint.exe
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory)] [string]$Exe,
  [string]$Simulator = "$PSScriptRoot/../target/release/printer-sim.exe",
  [string]$Out = "$PSScriptRoot/../target/smoke",
  # Only for its size in the report.
  [string]$Installer,
  [int]$Starts = 3,
  [int]$WindowTimeout = 30
)
Set-StrictMode -Version 3
$ErrorActionPreference = 'Stop'

$settingsFile = Join-Path $env:APPDATA 'tw.swiftprint.app/settings.json' # app_config_dir()
$settingsBackup = "$settingsFile.smoke-backup"
$ci = [bool]$env:GITHUB_ACTIONS
$Exe = (Resolve-Path $Exe).Path
$Simulator = (Resolve-Path $Simulator).Path
$Out = (New-Item -ItemType Directory -Force $Out).FullName
$exeName = Split-Path -Leaf $Exe
$work = (New-Item -ItemType Directory -Force (Join-Path ([IO.Path]::GetTempPath()) "swiftprint-smoke-$PID")).FullName
$failures = [Collections.Generic.List[string]]::new()
$warnings = [Collections.Generic.List[string]]::new()
$running = [Collections.Generic.List[object]]::new()

Add-Type -Path "$PSScriptRoot/ci/SmokeNative.cs"
$canDraw = $true
try { Add-Type -AssemblyName System.Drawing } catch { $canDraw = $false }

function Write-Failure([string]$Text) {
  $failures.Add($Text)
  if ($ci) { Write-Host "::error title=Smoke test::$Text" } else { Write-Host "FAILED: $Text" -ForegroundColor Red }
}

function Write-Problem([string]$Text) {
  $warnings.Add($Text)
  if ($ci) { Write-Host "::warning title=Smoke test::$Text" } else { Write-Host "warning: $Text" -ForegroundColor Yellow }
}

# ------------------------------------------------------------------ prepare ---

function Set-TestSettings {
  # The machine that printer-sim pretends to be, as discovery would have saved it.
  $serial = 'E73999A1N000042'
  $settings = [ordered]@{
    printer = [ordered]@{
      id = $serial; name = 'Brother DCP-1610W'; model = 'DCP-1610W'; ip = '127.0.0.1'
      mac = '30:05:5C:12:34:56'; serial = $serial; canPrint = $true; canScan = $true; source = 'manual'
    }
    theme = 'light'
    saveDir = $null
  }
  [void](New-Item -ItemType Directory -Force (Split-Path $settingsFile))
  # A backup that is still there comes from a run that was cut off: it holds the real settings.
  if ((Test-Path $settingsFile) -and -not (Test-Path $settingsBackup)) { Move-Item $settingsFile $settingsBackup }
  $settings | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM $settingsFile
}

function Restore-Settings {
  Remove-Item -Force $settingsFile -ErrorAction Ignore
  if (Test-Path $settingsBackup) { Move-Item $settingsBackup $settingsFile }
}

function New-SamplePdf([string]$Path) {
  $page = {
    param([string]$Title, [string]$Shapes)
    $body = "BT /F1 34 Tf 60 750 Td ($Title) Tj ET`nBT /F1 14 Tf 60 715 Td (The quick brown fox jumps over the lazy dog 0123456789) Tj ET`n$Shapes"
    "<< /Length $($body.Length) >>`nstream`n$body`nendstream"
  }
  $shapes = (0..9 | ForEach-Object { "0.$_ g $(60 + 47 * $_) 600 47 60 re f" }) -join "`n"
  $leaf = '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents {0} 0 R >>'
  $objects = @(
    '<< /Type /Catalog /Pages 2 0 R >>'
    '<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>'
    $leaf.Replace('{0}', '6')
    $leaf.Replace('{0}', '7')
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>'
    (& $page 'SwiftPrint smoke test, page 1' "$shapes`n0.1 0.5 0.3 rg 60 300 220 220 re f`n0 G 3 w 310 300 220 220 re S")
    (& $page 'SwiftPrint smoke test, page 2' $shapes)
  )
  $text = "%PDF-1.4`n"
  $offsets = for ($i = 0; $i -lt $objects.Count; $i++) {
    $text.Length
    $text += "$($i + 1) 0 obj`n$($objects[$i])`nendobj`n"
  }
  $start = $text.Length
  $text += "xref`n0 $($objects.Count + 1)`n0000000000 65535 f `n"
  $offsets | ForEach-Object { $text += "{0:D10} 00000 n `n" -f $_ }
  $text += "trailer`n<< /Size $($objects.Count + 1) /Root 1 0 R >>`nstartxref`n$start`n%%EOF`n"
  [IO.File]::WriteAllText($Path, $text, [Text.Encoding]::ASCII)
}

# Port 18080 is its web page.
function Test-Simulator {
  [Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners().Port -contains 18080
}

function Start-Simulator {
  if (Test-Simulator) { throw 'port 18080 is taken; is another simulated printer running?' }
  $log = Join-Path $Out 'printer-sim.log'
  $process = Start-Process -FilePath $Simulator -PassThru -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError "$log.err"
  $running.Add($process)
  foreach ($try in 1..100) {
    if ($process.HasExited) { break }
    if (Test-Simulator) { return }
    Start-Sleep -Milliseconds 100
  }
  throw "the simulated printer did not start: $(Get-Content -Raw "$log.err" -ErrorAction Ignore)"
}

function Get-WebViewVersion {
  $client = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
  foreach ($root in 'HKLM:\SOFTWARE\WOW6432Node', 'HKLM:\SOFTWARE', 'HKCU:\Software') {
    $version = Get-ItemPropertyValue -Path "$root\$client" -Name pv -ErrorAction Ignore
    if ($version) { return $version }
  }
}

# ------------------------------------------------------------------ measure ---

# The app's processes by role. WebView2 is found by its parent and by the name of its host.
function Get-Tree([int]$RootId) {
  $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, CommandLine)
  $children = $all | Group-Object ParentProcessId -AsHashTable -AsString
  $ids = [Collections.Generic.HashSet[int]]::new()
  $queue = [Collections.Generic.Queue[int]]::new()
  $queue.Enqueue($RootId)
  $all | Where-Object { $_.Name -eq 'msedgewebview2.exe' -and "$($_.CommandLine)" -like "*--webview-exe-name=$exeName*" } | ForEach-Object { $queue.Enqueue([int]$_.ProcessId) }
  while ($queue.Count) {
    $id = $queue.Dequeue()
    if ($ids.Add($id) -and $children -and $children.ContainsKey("$id")) {
      $children["$id"] | ForEach-Object { $queue.Enqueue([int]$_.ProcessId) }
    }
  }
  $names = @{}
  $all | ForEach-Object { $names[[int]$_.ProcessId] = $_.Name }
  @{
    app = @($RootId)
    webview = @($ids | Where-Object { $_ -ne $RootId -and $names[$_] -eq 'msedgewebview2.exe' })
    other = @($ids | Where-Object { $_ -ne $RootId -and $names[$_] -ne 'msedgewebview2.exe' })
  }
}

function Get-CpuSeconds($Ids) {
  $seconds = @{}
  if ($Ids) { Get-Process -Id $Ids -ErrorAction Ignore | ForEach-Object { $seconds[$_.Id] = [double]$_.CPU } }
  $seconds
}

function Get-PrivateBytes($Ids) {
  $sum = 0L
  foreach ($id in $Ids) {
    try {
      $sum += [Smoke.Native]::PrivateWorkingSet($id)
    } catch {
      $counter = Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$id" -Property WorkingSetPrivate -ErrorAction Ignore
      if ($counter) { $sum += [long]$counter.WorkingSetPrivate }
    }
  }
  $sum
}

# CPU is in percent of one core.
function Measure-Load([int]$RootId, [int]$Seconds) {
  $tree = Get-Tree $RootId
  $before = Get-CpuSeconds ($tree.app + $tree.webview + $tree.other)
  $clock = [Diagnostics.Stopwatch]::StartNew()
  Start-Sleep -Seconds $Seconds
  $tree = Get-Tree $RootId
  $elapsed = $clock.Elapsed.TotalSeconds
  $after = Get-CpuSeconds ($tree.app + $tree.webview + $tree.other)
  $result = [ordered]@{}
  foreach ($role in 'app', 'webview', 'other') {
    $ids = $tree[$role]
    if ($role -eq 'other' -and -not $ids) { continue }
    $cpu = 0.0
    foreach ($id in $ids) { if ($after.ContainsKey($id)) { $cpu += $after[$id] - ($before.ContainsKey($id) ? $before[$id] : 0) } }
    $handles = @(if ($ids) { Get-Process -Id $ids -ErrorAction Ignore | ForEach-Object HandleCount }) | Measure-Object -Sum
    $result[$role] = [ordered]@{
      processes = @($ids).Count
      privateMb = [math]::Round((Get-PrivateBytes $ids) / 1MB, 1)
      cpuPercent = [math]::Round(100 * $cpu / $elapsed, 2)
      handles = [int]$handles.Sum
    }
  }
  $result
}

# ------------------------------------------------------------------- look ----

function Get-Colours($Bitmap) {
  $colours = [Collections.Generic.HashSet[int]]::new()
  for ($y = 0; $y -lt 48; $y++) {
    for ($x = 0; $x -lt 48; $x++) {
      [void]$colours.Add($Bitmap.GetPixel([int][math]::Floor(($x + 0.5) * $Bitmap.Width / 48), [int][math]::Floor(($y + 0.5) * $Bitmap.Height / 48)).ToArgb())
    }
  }
  $colours.Count
}

# The inside of the window as a picture; the caller disposes of it.
function Get-Picture([IntPtr]$Window) {
  $width, $height = [Smoke.Native]::ClientSize($Window)
  if ($width -lt 1 -or $height -lt 1) { throw 'the window has no size' }
  $bitmap = [Drawing.Bitmap]::new($width, $height)
  $graphics = [Drawing.Graphics]::FromImage($bitmap)
  $dc = $graphics.GetHdc()
  try { $painted = [Smoke.Native]::PaintClient($Window, $dc) } finally { $graphics.ReleaseHdc($dc); $graphics.Dispose() }
  if (-not $painted) { $bitmap.Dispose(); throw 'the window cannot be painted' }
  $bitmap
}

# Milliseconds since the start until the page shows something, or $null.
function Wait-Content($Process, [datetime]$Started, [IntPtr]$Window, [int]$TimeoutMs) {
  if (-not $script:canDraw) { return $null }
  $clock = [Diagnostics.Stopwatch]::StartNew()
  try {
    while ($clock.ElapsedMilliseconds -lt $TimeoutMs -and -not $Process.HasExited) {
      $picture = Get-Picture $Window
      try { $filled = (Get-Colours $picture) -ge 4 } finally { $picture.Dispose() }
      if ($filled) { return [int]((Get-Date) - $Started).TotalMilliseconds }
      Start-Sleep -Milliseconds 20
    }
  } catch {
    $script:canDraw = $false
    Write-Problem "no pictures on this machine: $_"
  }
  $null
}

function Save-Desktop([string]$Name) {
  if (-not $canDraw) { return }
  try {
    $width, $height = [Smoke.Native]::ScreenSize()
    $bitmap = [Drawing.Bitmap]::new($width, $height)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
      $graphics.CopyFromScreen(0, 0, 0, 0, $bitmap.Size)
      $bitmap.Save((Join-Path $Out "$Name-desktop.png"), [Drawing.Imaging.ImageFormat]::Png)
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
  } catch { Write-Problem "${Name}: no picture of the desktop (is there an interactive one?): $_" }
}

function Save-Screenshots([string]$Name, [IntPtr]$Window) {
  if (-not $canDraw) { return }
  try {
    $picture = Get-Picture $Window
    try {
      $picture.Save((Join-Path $Out "$Name-window.png"), [Drawing.Imaging.ImageFormat]::Png)
      if ((Get-Colours $picture) -lt 4) { Write-Problem "${Name}: the window looks empty" }
    } finally { $picture.Dispose() }
  } catch { Write-Problem "${Name}: no picture of the window: $_" }
  [Smoke.Native]::BringToFront($Window)
  Start-Sleep -Milliseconds 300
  Save-Desktop $Name
}

# ------------------------------------------------------------------ the app ---

function Show-Evidence([string]$Name, [datetime]$Since) {
  foreach ($log in Get-ChildItem $Out -Filter "$Name.*.log") {
    if ($log.Length) { Write-Host "--- $($log.Name)"; Get-Content -Tail 40 $log.FullName | Write-Host }
  }
  $filter = @{ LogName = 'Application'; ProviderName = 'Application Error', 'Application Hang', 'Windows Error Reporting'; StartTime = $Since }
  Get-WinEvent -FilterHashtable $filter -MaxEvents 4 -ErrorAction Ignore | ForEach-Object { Write-Host "--- $($_.ProviderName)`n$($_.Message)" }
}

# So that the next start is not handed over to this one.
function Stop-Now($Process) {
  if ($Process.HasExited) { return }
  $Process.Kill($true)
  [void]$Process.WaitForExit(5000)
}

# Returns $null after a failure.
function Start-App([string]$Name, [string]$File) {
  $start = @{ FilePath = $Exe; PassThru = $true; RedirectStandardOutput = "$Out/$Name.out.log"; RedirectStandardError = "$Out/$Name.err.log" }
  if ($File) { $start.ArgumentList = "`"$File`"" }
  $process = Start-Process @start
  $null = $process.Handle # without it ExitCode stays empty
  $started = $process.StartTime ?? (Get-Date)
  $running.Add($process)
  $window = [Smoke.Native]::WaitForWindow($process, $WindowTimeout * 1000)
  $ms = [int]((Get-Date) - $started).TotalMilliseconds
  if (-not $window) {
    if ($process.HasExited) {
      Write-Failure "${Name}: the app ended with code $('0x{0:X}' -f $process.ExitCode) after $ms ms, before it had a window"
    } else {
      Write-Failure "${Name}: no window within $WindowTimeout s; visible: $([Smoke.Native]::Windows($process.Id) -join ', ')"
    }
    Save-Desktop $Name
    Stop-Now $process
    Show-Evidence $Name $started
    return
  }
  $content = Wait-Content $process $started $window.Handle 15000
  Write-Host "${Name}: $window after $ms ms, content after $content ms"
  [pscustomobject]@{ Name = $Name; Process = $process; Started = $started; Window = $window.Handle; Metrics = [ordered]@{ windowMs = $ms; contentMs = $content } }
}

function Test-Alive($App, [string]$When) {
  if (-not $App.Process.HasExited) { return $true }
  Write-Failure "$($App.Name): the app ended with code $('0x{0:X}' -f $App.Process.ExitCode) $When"
  Show-Evidence $App.Name $App.Started
  $false
}

function Stop-App($App) {
  $process = $App.Process
  if (-not (Test-Alive $App 'before it was closed')) { return }
  $tree = Get-Tree $process.Id
  $clock = [Diagnostics.Stopwatch]::StartNew()
  [Smoke.Native]::Close($App.Window)
  if (-not $process.WaitForExit(10000)) {
    Write-Failure "$($App.Name): still running 10 s after its window was closed"
    Stop-Now $process
    Show-Evidence $App.Name $App.Started
    return
  }
  $App.Metrics.closeMs = $clock.ElapsedMilliseconds
  $App.Metrics.exitCode = $process.ExitCode
  if ($process.ExitCode -ne 0) {
    Write-Failure "$($App.Name): exit code $('0x{0:X}' -f $process.ExitCode)"
    Show-Evidence $App.Name $App.Started
  }
  $said = Get-Content -Raw "$Out/$($App.Name).err.log"
  if ($said) { Write-Problem "$($App.Name): the app reported: $($said.Trim() -replace '\s*\r?\n', ' / ')" }
  $children = @($tree.webview + $tree.other)
  while ($children -and (Get-Process -Id $children -ErrorAction Ignore)) {
    if ($clock.Elapsed.TotalSeconds -gt 15) { Write-Problem "$($App.Name): child processes are left behind"; break }
    Start-Sleep -Milliseconds 100
  }
}

function Invoke-Round([string]$Name, [string]$File, [switch]$Minimise) {
  $app = Start-App $Name $File
  if (-not $app) { return }
  $app.Metrics.longestStallMs = [Smoke.Native]::LongestStall($app.Window, 8000)
  if (Test-Alive $app 'within 8 s') {
    Save-Screenshots $Name $app.Window
    $app.Metrics.idle = Measure-Load $app.Process.Id 10
  }
  if ($Minimise -and (Test-Alive $app 'while idle')) {
    [Smoke.Native]::Minimise($app.Window)
    Start-Sleep -Seconds 3
    if (-not [Smoke.Native]::IsMinimised($app.Window)) { Write-Problem "${Name}: the window did not minimise" }
    $app.Metrics.minimised = Measure-Load $app.Process.Id 10
    [Smoke.Native]::Restore($app.Window)
    $app.Metrics.stallAfterRestoreMs = [Smoke.Native]::LongestStall($app.Window, 2000)
    if (Test-Alive $app 'after it was restored') { Save-Screenshots "$Name-restored" $app.Window }
  }
  Stop-App $app
  $app.Metrics
}

# ------------------------------------------------------------------- report ---

function Get-Value($Table, [string]$Path) {
  foreach ($key in $Path.Split('.')) {
    if ($null -eq $Table -or -not $Table.Contains($key)) { return $null }
    $Table = $Table[$key]
  }
  $Table
}

function Write-Report($Metrics) {
  $Metrics | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8NoBOM (Join-Path $Out 'metrics.json')
  $cell = { param($Path, $Unit = '') $v = Get-Value $Metrics $Path; if ($null -eq $v) { '–' } else { "$v$Unit" } }
  $load = {
    param($Label, $Path, $Unit, $Budget)
    "| $Label | $(& $cell "home.idle.$Path" $Unit) | $(& $cell "home.minimised.$Path" $Unit) | $(& $cell "document.idle.$Path" $Unit) | $Budget |"
  }
  $lines = @(
    "### SwiftPrint on Windows: $($failures.Count ? 'failed' : 'passed')"
    ''
    $failures | ForEach-Object { "- ❌ $_" }
    $warnings | ForEach-Object { "- ⚠️ $_" }
    ''
    '| | Idle | Minimised | With a PDF | Budget |'
    '|---|--:|--:|--:|--:|'
    (& $load 'Rust process, private memory' 'app.privateMb' ' MB' '40 MB')
    (& $load 'WebView2, private memory' 'webview.privateMb' ' MB' '')
    (& $load 'WebView2 processes' 'webview.processes' '' '')
    (& $load 'Rust process, CPU of one core' 'app.cpuPercent' ' %' '≈ 0 minimised')
    (& $load 'WebView2, CPU of one core' 'webview.cpuPercent' ' %' '≈ 0 minimised')
    (& $load 'Rust process, handles' 'app.handles' '' '')
    ''
    '| | First start | With a PDF | Later starts (median) | Budget |'
    '|---|--:|--:|--:|--:|'
    "| Window visible | $(& $cell 'home.windowMs' ' ms') | $(& $cell 'document.windowMs' ' ms') | $(& $cell 'laterStarts.windowMs' ' ms') | |"
    "| Page has content | $(& $cell 'home.contentMs' ' ms') | $(& $cell 'document.contentMs' ' ms') | $(& $cell 'laterStarts.contentMs' ' ms') | 1500 ms |"
    "| Longest time the window did not answer | $(& $cell 'home.longestStallMs' ' ms') | $(& $cell 'document.longestStallMs' ' ms') | | 100 ms |"
    "| Closed after | $(& $cell 'home.closeMs' ' ms') | $(& $cell 'document.closeMs' ' ms') | | |"
    ''
    "SwiftPrint.exe $(& $cell 'exeMb' ' MB'), installer $(& $cell 'installerMb' ' MB'). $($Metrics.windows), WebView2 $($Metrics.webview2), $($Metrics.cores) cores, screen $($Metrics.screen), no GPU on GitHub's machines."
  )
  $lines | Write-Host
  if ($env:GITHUB_STEP_SUMMARY) { $lines | Add-Content -Encoding utf8NoBOM $env:GITHUB_STEP_SUMMARY }
}

function Get-Median($Values) {
  $sorted = @($Values | Where-Object { $null -ne $_ } | Sort-Object)
  if ($sorted) { $sorted[[math]::Floor($sorted.Count / 2)] }
}

# --------------------------------------------------------------------- run ----

$metrics = [ordered]@{
  commit = $env:GITHUB_SHA
  windows = [Environment]::OSVersion.VersionString
  cores = [Environment]::ProcessorCount
  webview2 = $null
  screen = $null
  exeMb = [math]::Round((Get-Item $Exe).Length / 1MB, 1)
  installerMb = if ($Installer) { [math]::Round((Get-Item $Installer).Length / 1MB, 1) }
}
$seeded = $false
try {
  if (Get-Process ([IO.Path]::GetFileNameWithoutExtension($Exe)) -ErrorAction Ignore) { throw 'the app is already running; close it first' }
  $metrics.webview2 = Get-WebViewVersion
  if (-not $metrics.webview2) { Write-Problem 'WebView2 is not installed here; the app cannot show its page' }
  # The runner has the Visual C++ runtime, a new PC does not: the exe must not need its DLLs.
  $imports = [regex]::Matches([Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Exe)), '(?i)(vcruntime|msvcp)140\w*\.dll') | ForEach-Object Value | Sort-Object -Unique
  if ($imports) { Write-Problem "the exe needs $($imports -join ', '), which a new PC does not have" }
  if ($ci) { [Smoke.Native]::EnlargeScreen() }
  $metrics.screen = [Smoke.Native]::ScreenSize() -join 'x'

  $seeded = $true
  Set-TestSettings
  Start-Simulator
  $env:SWIFTPRINT_SIM = '1'

  $metrics.home = Invoke-Round 'home' -Minimise
  $pdf = Join-Path $work '測試 文件.pdf' # a space and Chinese, as on the user's PC
  New-SamplePdf $pdf
  $metrics.document = Invoke-Round 'document' $pdf
  $later = @(for ($i = 1; $i -le $Starts; $i++) {
    $app = Start-App "start-$i"
    if (-not $app) { break }
    Start-Sleep -Seconds 1
    Stop-App $app
    $app.Metrics
  })
  if ($later) {
    $metrics.laterStarts = [ordered]@{
      windowMs = Get-Median ($later | ForEach-Object { $_.windowMs })
      contentMs = Get-Median ($later | ForEach-Object { $_.contentMs })
      all = $later
    }
  }
} catch {
  Write-Failure "$_"
  Write-Host $_.ScriptStackTrace
} finally {
  $running | ForEach-Object { Stop-Now $_ }
  if ($seeded) { Restore-Settings }
  Remove-Item -Recurse -Force $work -ErrorAction Ignore
  $metrics.failures = $failures
  $metrics.warnings = $warnings
  Write-Report $metrics
}
exit [int]($failures.Count -gt 0)
