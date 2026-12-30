<#
.SYNOPSIS
  同机对照采样（PERF-01 / 冷启动 / 退出残留）：启动指定程序，测窗口出现时间，空闲稳态采样进程组 CPU 与私有工作集，关闭后查残留。
  只应在隔离环境（独立测试用户、虚拟机或 CI 一次性机器）运行；旧版无法隔离 AppData。
.EXAMPLE
  ./perf-sample.ps1 -Exe "C:\new\valmoments-studio.exe" -Label new -Out out -Runs 3 -IdleSeconds 60
#>
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Label, [string]$Out = '.', [int]$Runs = 3, [int]$IdleSeconds = 60, [string]$ProfileDir = '')
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$lp = [Environment]::ProcessorCount
$exeName = [IO.Path]::GetFileNameWithoutExtension($Exe)

function Group-Ids([int]$root) {
  # 子进程创建时间不得早于父进程（避免 PID 复用把无关进程算进来）
  $all = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CreationDate, CommandLine)
  $byId = @{}; foreach ($p in $all) { $byId[[int]$p.ProcessId] = $p }
  $ids = New-Object System.Collections.Generic.HashSet[int]
  if (-not $byId.ContainsKey($root)) { return @() }
  [void]$ids.Add($root)
  do {
    $n = $ids.Count
    foreach ($p in $all) {
      $par = [int]$p.ParentProcessId
      if ($ids.Contains($par) -and [int]$p.ProcessId -ne $par -and $p.CreationDate -ge $byId[$par].CreationDate) { [void]$ids.Add([int]$p.ProcessId) }
    }
  } while ($ids.Count -ne $n)
  if ($ProfileDir) { foreach ($p in $all | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($ProfileDir) }) { [void]$ids.Add([int]$p.ProcessId) } }
  return @($ids)
}

$starts = @()
for ($i = 0; $i -lt $Runs; $i++) {
  if ($ProfileDir) { $env:VM_PROFILE_DIR = $ProfileDir }
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $p = Start-Process -FilePath $Exe -PassThru
  $ms = $null
  for ($k = 0; $k -lt 600; $k++) {
    Start-Sleep -Milliseconds 50
    $p.Refresh()
    if ($p.MainWindowHandle -ne 0) { $ms = $sw.ElapsedMilliseconds; break }
    if ($p.HasExited) { break }
  }
  $starts += $ms
  if ($i -lt $Runs - 1) { $null = $p.CloseMainWindow(); Start-Sleep 4; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }; Get-Process -Name $exeName -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 3 }
}
# 按进程类型分解私有工作集（主进程 / WebView2 浏览器、渲染、GPU、工具进程 / ffmpeg 等媒体子进程）
function Breakdown {
  $ids = Group-Ids $p.Id
  $procs = @(Get-CimInstance Win32_Process | Where-Object { $ids -contains [int]$_.ProcessId })
  $perf = @(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids -contains [int]$_.IDProcess })
  $out = [ordered]@{}
  foreach ($q in $procs) {
    $kind = if ([int]$q.ProcessId -eq $p.Id) { 'main' }
      elseif ($q.Name -like 'msedgewebview2*') { if ($q.CommandLine -match '--type=([\w-]+)') { 'webview-' + $Matches[1] } else { 'webview-browser' } }
      elseif ($q.Name -like 'ffmpeg*' -or $q.Name -like 'ffprobe*') { 'media' } else { 'other-' + $q.Name }
    $ws = ($perf | Where-Object { [int]$_.IDProcess -eq [int]$q.ProcessId } | Measure-Object WorkingSetPrivate -Sum).Sum
    $out[$kind] = [math]::Round((($out[$kind] ?? 0) * 1MB + $ws) / 1MB, 1)
  }
  return $out
}
function Sample-Window([int]$secs) {
  $out = @()
  for ($t = 0; $t -le $secs; $t++) {
    $ids = Group-Ids $p.Id
    $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids -contains [int]$_.IDProcess }
    $cpu = 0.0
    foreach ($id in $ids) { $q = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($q) { $cpu += $q.TotalProcessorTime.TotalSeconds } }
    $out += [pscustomobject]@{ t = $t; procs = $ids.Count; ws_private = ($perf | Measure-Object WorkingSetPrivate -Sum).Sum; cpu_s = $cpu }
    Start-Sleep -Seconds 1
  }
  return $out
}
Start-Sleep -Seconds 15
# 前台空闲：窗口可见
$samples = Sample-Window $IdleSeconds
$fgParts = Breakdown
$cpuPct = 100.0 * ($samples[-1].cpu_s - $samples[0].cpu_s) / [math]::Max(1, $IdleSeconds) / $lp
$avg = ($samples | Measure-Object ws_private -Average).Average / 1MB
$peak = ($samples | Measure-Object ws_private -Maximum).Maximum / 1MB
# 后台空闲：最小化主窗口（模拟玩家切回游戏），10 秒后再采样同样时长
Add-Type -Namespace VmPerf -Name U32 -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);' -ErrorAction SilentlyContinue
$p.Refresh()
$null = [VmPerf.U32]::ShowWindow($p.MainWindowHandle, 6)
Start-Sleep -Seconds 10
$bg = Sample-Window $IdleSeconds
$bgParts = Breakdown
$bgCpu = 100.0 * ($bg[-1].cpu_s - $bg[0].cpu_s) / [math]::Max(1, $IdleSeconds) / $lp
$bgAvg = ($bg | Measure-Object ws_private -Average).Average / 1MB
$null = [VmPerf.U32]::ShowWindow($p.MainWindowHandle, 9)
# 恢复：还原窗口 10 秒后采样 20 秒
Start-Sleep -Seconds 10
$rs = Sample-Window 20
$rsAvg = ($rs | Measure-Object ws_private -Average).Average / 1MB
$rsParts = Breakdown
$null = $p.CloseMainWindow(); Start-Sleep 6; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
Start-Sleep 10
$left = @(Get-Process -Name $exeName -ErrorAction SilentlyContinue).Count
if ($ProfileDir) { $left += @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($ProfileDir) }).Count }
$res = [ordered]@{
  label = $Label; exe = $Exe; runs = $Runs; window_ms = $starts; idle_seconds = $IdleSeconds
  idle_cpu_pct = [math]::Round($cpuPct, 3); idle_ws_private_avg_mib = [math]::Round($avg, 1); idle_ws_private_peak_mib = [math]::Round($peak, 1)
  max_procs = ($samples | Measure-Object procs -Maximum).Maximum; residue_after_10s = $left
  bg_cpu_pct = [math]::Round($bgCpu, 3); bg_ws_private_avg_mib = [math]::Round($bgAvg, 1); restore_ws_private_avg_mib = [math]::Round($rsAvg, 1)
  breakdown_mib = [ordered]@{ foreground = $fgParts; minimized = $bgParts; restored = $rsParts }
  logical_processors = $lp; os = [Environment]::OSVersion.VersionString; cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
  note = '窗口出现时间 = 进程启动到主窗口句柄出现（不等于首屏可交互）；空闲 = 启动后 15 秒再采样；后台 = 最小化 10 秒后再采样'
  samples = $samples; bg_samples = $bg
}
$res | ConvertTo-Json -Depth 4 | Out-File -Encoding utf8 (Join-Path $Out "perf-$Label.json")
Write-Host ("{0}: 窗口 {1} ms | CPU {2}% | 私有工作集 平均 {3} MiB 峰值 {4} MiB | 后台 {7} MiB / CPU {8}% | 进程 {5} | 退出残留 {6}" -f $Label, ($starts -join '/'), $res.idle_cpu_pct, $res.idle_ws_private_avg_mib, $res.idle_ws_private_peak_mib, $res.max_procs, $left, $res.bg_ws_private_avg_mib, $res.bg_cpu_pct)
