<#
.SYNOPSIS
  第七轮 D：前台常驻内存「每次一项」改动的同机交替对照（基线与改动交替 5 对，ABAB…，每对先后轮换）。
  每次调用 perf-sample.ps1（Runs=1）测前台空闲私有工作集、CPU、窗口出现时间、最小化与还原；输出逐对差值与中位数。
  改动用两种方式之一给出：-ChangeExe（另一份构建）或 -ChangeEnv 'NAME=VALUE'（同一构建的开关）。不得用「首次点击才加载」换空闲数字：
  请同时在 minrestore-check.ps1 / 手动记录首个可操作时间与恢复首帧。
.EXAMPLE
  ./foreground-ab.ps1 -BaseExe C:\vm\a.exe -ChangeEnv 'VM_THUMB_RELEASE=1' -Item thumb-release -Out out -ProfileRoot C:\vmtest
#>
param([Parameter(Mandatory)][string]$BaseExe, [string]$ChangeExe = '', [string]$ChangeEnv = '', [Parameter(Mandatory)][string]$Item,
  [int]$Pairs = 5, [int]$IdleSeconds = 60, [string]$Out = '.', [Parameter(Mandatory)][string]$ProfileRoot)
$ErrorActionPreference = 'Stop'
if ($Pairs -lt 5) { throw '至少 5 对' }
if (-not $ChangeExe -and -not $ChangeEnv) { throw '需要 -ChangeExe 或 -ChangeEnv' }
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$sample = Join-Path $PSScriptRoot 'perf-sample.ps1'
function Run([string]$side, [int]$i) {
  $exe = if ($side -eq 'change' -and $ChangeExe) { $ChangeExe } else { $BaseExe }
  $name = $null
  if ($side -eq 'change' -and $ChangeEnv) { $name, $val = $ChangeEnv -split '=', 2; Set-Item -Path "Env:$name" -Value $val }
  $prof = Join-Path $ProfileRoot "$Item-$side-$i"
  Remove-Item -Recurse -Force $prof -ErrorAction SilentlyContinue
  & $sample -Exe $exe -Label "$Item-$side-$i" -Out $Out -Runs 1 -IdleSeconds $IdleSeconds -ProfileDir $prof | Out-Host
  if ($name) { Remove-Item -Path "Env:$name" -ErrorAction SilentlyContinue }
  return Get-Content (Join-Path $Out "perf-$Item-$side-$i.json") -Raw | ConvertFrom-Json
}
$pairs = @()
for ($i = 0; $i -lt $Pairs; $i++) {
  $order = if ($i % 2 -eq 0) { @('base', 'change') } else { @('change', 'base') }
  $r = @{}
  foreach ($s in $order) { $r[$s] = Run $s $i }
  $pairs += [ordered]@{ pair = $i + 1; order = $order
    base_ws = $r.base.idle_ws_private_avg_mib; change_ws = $r.change.idle_ws_private_avg_mib; diff_ws = [math]::Round($r.change.idle_ws_private_avg_mib - $r.base.idle_ws_private_avg_mib, 1)
    base_cpu = $r.base.idle_cpu_pct; change_cpu = $r.change.idle_cpu_pct; base_window_ms = $r.base.window_ms[0]; change_window_ms = $r.change.window_ms[0]
    base_restore_ws = $r.base.restore_ws_private_avg_mib; change_restore_ws = $r.change.restore_ws_private_avg_mib
    residue = $r.base.residue_after_10s + $r.change.residue_after_10s }
}
$d = @($pairs | ForEach-Object { $_.diff_ws } | Sort-Object)
$med = $d[[int][math]::Floor(($d.Count - 1) / 2)]
$res = [ordered]@{ tool = 'foreground-ab.ps1'; item = $Item; pairs = $pairs; median_diff_ws_mib = $med
  all_pairs_same_sign = (@($d | Where-Object { $_ -lt 0 }).Count -eq $d.Count) -or (@($d | Where-Object { $_ -gt 0 }).Count -eq $d.Count)
  note = '负值 = 改动更省；只有 5 对同号且首个可操作时间、恢复首帧不变差时才算有效改进' }
$res | ConvertTo-Json -Depth 5 | Out-File -Encoding utf8 (Join-Path $Out "fgab-$Item.json")
Write-Host ("{0}: 前台私有工作集差值中位数 {1} MiB（5 对同号：{2}）" -f $Item, $med, $res.all_pairs_same_sign)
