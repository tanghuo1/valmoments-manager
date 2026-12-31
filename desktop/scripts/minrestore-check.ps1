<#
.SYNOPSIS
  第七轮 D：最小化还原可靠性自动检查（Windows 真机/隔离机）。
  启动被测程序（独立资料目录 + VM_MEMTRIM_LOG），按 1/5/15/30/60 秒与长时（-LongSeconds）最小化后还原，
  每次读取应用写入的日志：挂起各步系统调用与 TrySuspend 回调结果（memtrim 事件）、前端还原检查（滚动、选区、声音、进度、草稿、队列、恢复到可交互耗时）。
  同时采样进程组私有工作集（最小化前 / 最小化末 / 还原后）。快速连续模式（-Rapid N）连续最小化还原 N 次。
  场景（idle / edit / play / export）需要先把应用摆到该状态：默认提示操作者准备好后按回车；-NoPrompt 时直接按当前状态记录场景名。
  只应在隔离环境运行；不读用户素材（请给 -ProfileDir 指向新建的测试资料目录）。
.EXAMPLE
  ./minrestore-check.ps1 -Exe C:\vm\valmoments-studio.exe -ProfileDir C:\vmtest\p1 -Scenario idle -Out out -LongSeconds 600
#>
param(
  [Parameter(Mandatory)][string]$Exe,
  [Parameter(Mandatory)][string]$ProfileDir,
  [ValidateSet('idle', 'edit', 'play', 'export')][string]$Scenario = 'idle',
  [int[]]$Durations = @(1, 5, 15, 30, 60),
  [int]$LongSeconds = 0,
  [int]$Rapid = 5,
  [string]$Out = '.',
  [switch]$NoPrompt,
  [switch]$DisableSuspend
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $Out, $ProfileDir | Out-Null
$log = Join-Path $Out ("memtrim-{0}-{1}.jsonl" -f $Scenario, (Get-Date -Format 'yyyyMMddHHmmss'))
$env:VM_PROFILE_DIR = $ProfileDir
$env:VM_MEMTRIM_LOG = $log
if ($DisableSuspend) { $env:VM_HIDDEN_SUSPEND = '0' } else { Remove-Item Env:VM_HIDDEN_SUSPEND -ErrorAction SilentlyContinue }
Add-Type -Namespace VmMin -Name U32 -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int cmd);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);
[DllImport("user32.dll")] public static extern bool IsIconic(System.IntPtr h);
'@ -ErrorAction SilentlyContinue

function Group-Ws([int]$root) {
  $all = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, CreationDate, CommandLine)
  $ids = New-Object System.Collections.Generic.HashSet[int]; [void]$ids.Add($root)
  do { $n = $ids.Count; foreach ($q in $all) { if ($ids.Contains([int]$q.ParentProcessId)) { [void]$ids.Add([int]$q.ProcessId) } } } while ($ids.Count -ne $n)
  $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids.Contains([int]$_.IDProcess) }
  return [math]::Round((($perf | Measure-Object WorkingSetPrivate -Sum).Sum) / 1MB, 1)
}
function Read-Log([int]$from) {
  if (-not (Test-Path $log)) { return @() }
  $lines = @(Get-Content $log -Encoding utf8)
  if ($lines.Count -le $from) { return @() }
  return @($lines[$from..($lines.Count - 1)] | ForEach-Object { $_ | ConvertFrom-Json })
}
function Line-Count { if (Test-Path $log) { return @(Get-Content $log -Encoding utf8).Count } else { return 0 } }

$p = Start-Process -FilePath $Exe -PassThru
for ($k = 0; $k -lt 600 -and $p.MainWindowHandle -eq 0; $k++) { Start-Sleep -Milliseconds 100; $p.Refresh() }
if ($p.MainWindowHandle -eq 0) { throw '主窗口没有出现' }
Start-Sleep -Seconds 8
if (-not $NoPrompt) { Read-Host "请把应用摆到场景「$Scenario」（编辑未保存 / 播放中 / 导出中 / 空闲），准备好后按回车" | Out-Null }
$h = $p.MainWindowHandle
$runs = @()
function One([int]$secs, [string]$kind) {
  $from = Line-Count
  $ws0 = Group-Ws $p.Id
  $null = [VmMin.U32]::ShowWindow($h, 6)          # SW_MINIMIZE
  Start-Sleep -Seconds ([math]::Max(0, $secs - 1))
  $wsMin = Group-Ws $p.Id
  Start-Sleep -Milliseconds 900
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $null = [VmMin.U32]::ShowWindow($h, 9)          # SW_RESTORE
  $null = [VmMin.U32]::SetForegroundWindow($h)
  $resume = $null
  for ($k = 0; $k -lt 100 -and -not $resume; $k++) {
    Start-Sleep -Milliseconds 100
    $resume = Read-Log $from | Where-Object { $_.kind -eq 'resume' } | Select-Object -Last 1
  }
  $restoreMs = $sw.ElapsedMilliseconds
  Start-Sleep -Seconds 3
  $ws1 = Group-Ws $p.Id
  $ev = @(Read-Log $from | Where-Object { $_.kind -eq 'memtrim' } | ForEach-Object { $_.event })
  return [ordered]@{
    kind = $kind; minimized_sec = $secs; scenario = $Scenario
    memtrim_events = $ev; memtrim_errors = @($ev | Where-Object { -not $_.ok }).Count
    suspend_result = (@($ev | Where-Object { $_.step -eq 'suspend_done' } | Select-Object -Last 1) | ForEach-Object { if ($_.ok) { if ($_.detail) { $_.detail } else { 'suspended' } } else { 'error: ' + $_.detail } })
    resume_record = $resume.record; resume_diffs = @($resume.record.diffs); to_interactive_ms = $resume.record.to_interactive_ms
    restore_to_record_ms = $(if ($resume) { $restoreMs } else { $null }); iconic_after = [VmMin.U32]::IsIconic($h)
    ws_before_mib = $ws0; ws_minimized_mib = $wsMin; ws_restored_mib = $ws1
    ok = ($resume -ne $null) -and (@($resume.record.diffs).Count -eq 0) -and (@($ev | Where-Object { -not $_.ok }).Count -eq 0) -and -not [VmMin.U32]::IsIconic($h)
  }
}
foreach ($s in $Durations) { $runs += One $s 'timed'; Start-Sleep -Seconds 2 }
if ($LongSeconds -gt 0) { $runs += One $LongSeconds 'long' }
for ($i = 0; $i -lt $Rapid; $i++) { $runs += One 1 'rapid' }
$null = $p.CloseMainWindow(); Start-Sleep 6; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
$res = [ordered]@{
  tool = 'minrestore-check.ps1'; exe = $Exe; scenario = $Scenario; suspend_enabled = -not $DisableSuspend; log = $log
  os = [Environment]::OSVersion.VersionString; runs = $runs
  ok = @($runs | Where-Object { -not $_.ok }).Count -eq 0
  note = '挂起回调结果、失败原因来自应用日志（memtrim 事件）；滚动/选区/声音/进度/草稿/队列与恢复到可交互耗时来自前端还原检查；内存回升不能单独证明画面与编辑状态正常'
}
$res | ConvertTo-Json -Depth 8 | Out-File -Encoding utf8 (Join-Path $Out "minrestore-$Scenario.json")
Write-Host ("minrestore {0}: {1}/{2} 次通过" -f $Scenario, @($runs | Where-Object { $_.ok }).Count, $runs.Count)
exit $(if ($res.ok) { 0 } else { 1 })
