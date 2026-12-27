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
Start-Sleep -Seconds 15
$samples = @()
for ($t = 0; $t -le $IdleSeconds; $t++) {
  $ids = Group-Ids $p.Id
  $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids -contains [int]$_.IDProcess }
  $cpu = 0.0
  foreach ($id in $ids) { $q = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($q) { $cpu += $q.TotalProcessorTime.TotalSeconds } }
  $samples += [pscustomobject]@{ t = $t; procs = $ids.Count; ws_private = ($perf | Measure-Object WorkingSetPrivate -Sum).Sum; cpu_s = $cpu }
  Start-Sleep -Seconds 1
}
$cpuPct = 100.0 * ($samples[-1].cpu_s - $samples[0].cpu_s) / [math]::Max(1, $IdleSeconds) / $lp
$avg = ($samples | Measure-Object ws_private -Average).Average / 1MB
$peak = ($samples | Measure-Object ws_private -Maximum).Maximum / 1MB
$null = $p.CloseMainWindow(); Start-Sleep 6; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
Start-Sleep 10
$left = @(Get-Process -Name $exeName -ErrorAction SilentlyContinue).Count
if ($ProfileDir) { $left += @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($ProfileDir) }).Count }
$res = [ordered]@{
  label = $Label; exe = $Exe; runs = $Runs; window_ms = $starts; idle_seconds = $IdleSeconds
  idle_cpu_pct = [math]::Round($cpuPct, 3); idle_ws_private_avg_mib = [math]::Round($avg, 1); idle_ws_private_peak_mib = [math]::Round($peak, 1)
  max_procs = ($samples | Measure-Object procs -Maximum).Maximum; residue_after_10s = $left
  logical_processors = $lp; os = [Environment]::OSVersion.VersionString; cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
  note = '窗口出现时间 = 进程启动到主窗口句柄出现（不等于首屏可交互）；空闲 = 启动后 15 秒再采样'
  samples = $samples
}
$res | ConvertTo-Json -Depth 4 | Out-File -Encoding utf8 (Join-Path $Out "perf-$Label.json")
Write-Host ("{0}: 窗口 {1} ms | CPU {2}% | 私有工作集 平均 {3} MiB 峰值 {4} MiB | 进程 {5} | 退出残留 {6}" -f $Label, ($starts -join '/'), $res.idle_cpu_pct, $res.idle_ws_private_avg_mib, $res.idle_ws_private_peak_mib, $res.max_procs, $left)
