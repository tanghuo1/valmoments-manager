<#
.SYNOPSIS
  ValMoments Studio 独立复测入口（计划 05-A）。从仓库根目录或 desktop 目录调用均可，支持含空格和中文的路径。

.EXAMPLE
  ./desktop/scripts/verify.ps1 -Suite Preflight
  ./desktop/scripts/verify.ps1 -Suite All
  ./desktop/scripts/verify.ps1 -Suite LiveMatch -TestProfile "D:\VM 测试资料"
  ./desktop/scripts/verify.ps1 -Suite Bench -BaselineDir "C:\隔离\ValMoments v0.26"

.NOTES
  需要 PowerShell 7（pwsh）。
  退出码：0 指定自动项目全部通过；1 断言或构建失败；2 环境缺失或必测项未执行（失败优先）。
  每次运行生成 artifacts/verify/<run-id>/：summary.json、各组 cases、命令日志。不复用上一次的 PASS。
  脚本不静默安装系统组件、不结束用户旧版进程、不改动用户原片；测试资料一律放在本次 run 的独立目录。
#>
param(
  [ValidateSet('Preflight', 'Core', 'Media', 'UI', 'Package', 'All', 'LiveMatch', 'Bench')]
  [string]$Suite = 'All',
  [string]$TestProfile = '',
  [string]$BaselineDir = '',
  [string]$Installer = '',
  [int]$IdleSeconds = 60
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$Desktop = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Repo = (Resolve-Path (Join-Path $Desktop '..')).Path
$RunId = (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + $Suite.ToLower()
$Out = Join-Path $Desktop "artifacts/verify/$RunId"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Cases = New-Object System.Collections.ArrayList
$Started = Get-Date

function Add-Case([string]$id, [string]$status, [string]$expected, [string]$actual, [string]$evidence = '', [string]$reason = '', [string]$kind = 'automated') {
  [void]$Cases.Add([ordered]@{ id = $id; status = $status; expected = $expected; actual = $actual; evidence = $evidence; reason = $reason; kind = $kind })
  $c = @{ PASS = 'Green'; FAIL = 'Red'; BLOCKED = 'Yellow'; NOT_RUN = 'DarkYellow' }[$status]
  Write-Host ("[{0}] {1}: {2}" -f $status, $id, $actual) -ForegroundColor $c
}

function Run-Step([string]$id, [string]$cmd, [string[]]$argv, [string]$cwd = $Desktop, [hashtable]$envs = @{}) {
  $log = Join-Path $Out ("$id.log" -replace '[^\w\.\-]', '_')
  $t0 = Get-Date
  $old = @{}
  foreach ($k in $envs.Keys) { $old[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $envs[$k]) }
  try {
    Push-Location $cwd
    & $cmd @argv *>&1 | Tee-Object -FilePath $log | Out-Null
    $code = $LASTEXITCODE
  } catch {
    $_ | Out-File -Append $log
    $code = 99
  } finally {
    Pop-Location
    foreach ($k in $envs.Keys) { [Environment]::SetEnvironmentVariable($k, $old[$k]) }
  }
  $sec = [int]((Get-Date) - $t0).TotalSeconds
  Add-Content (Join-Path $Out 'commands.txt') ("{0}`t{1} {2}`texit={3}`t{4}s" -f $id, $cmd, ($argv -join ' '), $code, $sec)
  return @{ code = $code; log = $log; sec = $sec }
}

function Tool-Version([string]$exe, [string]$arg = '--version') {
  try { return (& $exe $arg 2>&1 | Select-Object -First 1).ToString() } catch { return $null }
}

$FfDir = Join-Path $Desktop 'ffmpeg-bin'
$Required = 'trim', 'atrim', 'setpts', 'asetpts', 'scale', 'setsar', 'pad', 'fps', 'aresample', 'anullsrc', 'apad', 'concat', 'tpad'

function Suite-Preflight {
  foreach ($t in @('cargo', 'rustc', 'node', 'pnpm')) {
    $v = Tool-Version $t
    if ($v) { Add-Case "PRE.$t" 'PASS' "$t 可用" $v } else { Add-Case "PRE.$t" 'BLOCKED' "$t 可用" '未找到' '' "缺少 $t；请按 docs/rewrite/BUILD.md 准备环境" 'environment' }
  }
  $tc = (Get-Content (Join-Path $Desktop 'rust-toolchain.toml') -Raw) -match 'channel = "([^"]+)"'
  Add-Case 'PRE.toolchain' ($(if ($tc) { 'PASS' } else { 'FAIL' })) '锁定 Rust 工具链' $Matches[1]
  foreach ($f in @('Cargo.lock', 'ui/pnpm-lock.yaml')) {
    if (Test-Path (Join-Path $Desktop $f)) { Add-Case "PRE.lock.$f" 'PASS' '锁文件存在' $f } else { Add-Case "PRE.lock.$f" 'FAIL' '锁文件存在' '缺失' }
  }
  $ff = Join-Path $FfDir 'ffmpeg.exe'; $fp = Join-Path $FfDir 'ffprobe.exe'
  if ((Test-Path $ff) -and (Test-Path $fp)) {
    $filters = (& $ff -hide_banner -filters 2>&1) -join "`n"
    $missing = $Required | Where-Object { $filters -notmatch "\s$_\s" }
    Add-Case 'PRE.ffmpeg.filters' ($(if ($missing) { 'FAIL' } else { 'PASS' })) ('滤镜齐全：' + ($Required -join ',')) ($(if ($missing) { '缺少 ' + ($missing -join ',') } else { (Tool-Version $ff '-version') }))
    $enc = (& $ff -hide_banner -encoders 2>&1) -join "`n"
    $e = @('h264_nvenc', 'h264_amf', 'h264_mf', 'libx264', 'aac') | ForEach-Object { "$_=" + ($enc -match "\s$_\s") }
    Add-Case 'PRE.ffmpeg.encoders' 'PASS' '列出编码器' ($e -join ' ')
    $tlog = Join-Path $Out 'pre.ffmpeg.testsrc.log'
    & $ff -hide_banner -y -filter_complex 'testsrc2=size=320x240:rate=30:duration=1,format=yuv420p' -c:v libx264 -preset veryfast -f mp4 (Join-Path $Out 'pre-x264.mp4') *>&1 | Out-File -Encoding utf8 $tlog
    $ok = $LASTEXITCODE -eq 0
    Add-Case 'PRE.ffmpeg.x264_trial' ($(if ($ok) { 'PASS' } else { 'FAIL' })) '随包 ffmpeg 能用 testsrc2 + libx264 试编码' "exit=$LASTEXITCODE" 'pre.ffmpeg.testsrc.log'
  } else {
    Add-Case 'PRE.ffmpeg' 'BLOCKED' 'desktop/ffmpeg-bin 下有 ffmpeg.exe/ffprobe.exe' '缺失' '' '先运行 tools/ffmpeg/build_ffmpeg_win.sh 或下载 CI 产物 ffmpeg-win' 'environment'
  }
  $tmp = Join-Path $Out 'profile'
  New-Item -ItemType Directory -Force -Path $tmp | Out-Null
  Add-Case 'PRE.profile' 'PASS' '独立测试资料目录可写' $tmp
}

function Suite-Core {
  $r = Run-Step 'core.fmt' 'cargo' @('fmt', '--all', '--check')
  Add-Case 'CORE.fmt' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) 'cargo fmt 无差异' "exit=$($r.code)" (Split-Path $r.log -Leaf)
  $r = Run-Step 'core.clippy' 'cargo' @('clippy', '-p', 'vm-core', '-p', 'vm-library', '-p', 'vm-media', '-p', 'vm-jobs', '--', '-D', 'clippy::correctness')
  Add-Case 'CORE.clippy' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) 'clippy 无正确性错误' "exit=$($r.code)" (Split-Path $r.log -Leaf)
  $r = Run-Step 'core.test' 'cargo' @('test', '-p', 'vm-core', '-p', 'vm-library', '-p', 'vm-media', '-p', 'vm-jobs', '--', '--test-threads=2') $Desktop @{ VM_ALLOW_PATH_FFMPEG = '' }
  $passed = (Select-String -Path $r.log -Pattern 'test result: ok\. (\d+) passed' -AllMatches).Matches | ForEach-Object { [int]$_.Groups[1].Value } | Measure-Object -Sum
  Add-Case 'CORE.cargo_test' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) 'DATA-01～06/MATCH-01/区间/模板/撤销/乱序/缓存 单元与集成测试全过' "exit=$($r.code)，通过 $($passed.Sum) 项" (Split-Path $r.log -Leaf)
  $ui = Join-Path $Desktop 'ui'
  $r = Run-Step 'ui.install' 'pnpm' @('install', '--frozen-lockfile') $ui
  $r = Run-Step 'ui.check' 'pnpm' @('run', 'check') $ui
  Add-Case 'CORE.ui_typecheck' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '前端类型检查无错误' "exit=$($r.code)" (Split-Path $r.log -Leaf)
  $r = Run-Step 'ui.test' 'pnpm' @('run', 'test') $ui
  Add-Case 'CORE.ui_tests' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '前端单元测试通过（类型往返、时间换算）' "exit=$($r.code)" (Split-Path $r.log -Leaf)
}

function Suite-Media {
  if (-not (Test-Path (Join-Path $FfDir 'ffmpeg.exe'))) { Add-Case 'MEDIA' 'BLOCKED' '随包媒体工具' '缺失' '' '缺 desktop/ffmpeg-bin' 'environment'; return }
  $r = Run-Step 'media.build' 'cargo' @('build', '--release', '-p', 'vmtest')
  if ($r.code -ne 0) { Add-Case 'MEDIA.build' 'FAIL' '构建 vmtest' "exit=$($r.code)" (Split-Path $r.log -Leaf); return }
  $work = Join-Path $Out 'media work 测试'
  $exe = Join-Path $Desktop 'target/release/vmtest.exe'
  if (-not (Test-Path $exe)) { $exe = Join-Path ($env:CARGO_TARGET_DIR ?? (Join-Path $Desktop 'target')) 'release/vmtest.exe' }
  $r = Run-Step 'media.run' $exe @('media', $work, $Out) $Desktop @{ VM_FFMPEG_DIR = $FfDir }
  $j = Join-Path $Out 'media-cases.json'
  if (Test-Path $j) {
    $m = Get-Content $j -Raw -Encoding UTF8 | ConvertFrom-Json
    foreach ($c in $m.cases) { Add-Case $c.id $c.status $c.expected $c.actual 'media-cases.json' $c.reason $c.kind }
  } else {
    Add-Case 'MEDIA.run' 'FAIL' 'Media 组输出结果' "exit=$($r.code)，无结果文件" (Split-Path $r.log -Leaf)
  }
  Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
  $r = Run-Step 'bench.search10k' $exe @('search10k', $Out) $Desktop
  if (Test-Path (Join-Path $Out 'search10k.json')) {
    $q = Get-Content (Join-Path $Out 'search10k.json') -Raw | ConvertFrom-Json
    Add-Case 'BENCH.query_10k' ($(if ($q.p95_ms -le 100) { 'PASS' } else { 'FAIL' })) '万条索引 50 次查询 P95≤100 ms（检索层，不含界面）' ("P50 {0:N2} ms，P95 {1:N2} ms" -f $q.p50_ms, $q.p95_ms) 'search10k.json'
  }
}

function Find-AppExe {
  if ($Installer) { return $null }
  foreach ($p in @((Join-Path $Desktop 'target/release/valmoments-studio.exe'), (Join-Path ($env:CARGO_TARGET_DIR ?? 'x') 'release/valmoments-studio.exe'))) { if (Test-Path $p) { return $p } }
  return $null
}

function Get-Group([int]$rootPid, [string]$profileDir) {
  # 进程组：主进程及其全部后代（WebView2 浏览器/渲染/GPU/辅助、ffmpeg 工作进程），以 PID+启动时间去重
  $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CreationDate, CommandLine
  $set = @{}; $queue = New-Object System.Collections.Queue
  $queue.Enqueue($rootPid)
  while ($queue.Count) {
    $p = $queue.Dequeue()
    foreach ($c in $all | Where-Object { $_.ProcessId -eq $p -or $_.ParentProcessId -eq $p }) {
      $key = "$($c.ProcessId)@$($c.CreationDate)"
      if (-not $set.ContainsKey($key)) { $set[$key] = $c; if ($c.ProcessId -ne $p) { $queue.Enqueue($c.ProcessId) } }
    }
  }
  # WebView2 浏览器进程可能由系统服务拉起，按本次专用资料目录补齐
  foreach ($c in $all | Where-Object { $_.Name -like 'msedgewebview2*' -and $_.CommandLine -and $_.CommandLine.Contains($profileDir) }) {
    $set["$($c.ProcessId)@$($c.CreationDate)"] = $c
  }
  return $set.Values
}

function Sample-Group([int]$rootPid, [string]$profileDir, [int]$seconds) {
  $samples = @(); $cpuPrev = @{}; $t0 = Get-Date
  $lp = [Environment]::ProcessorCount
  for ($i = 0; $i -le $seconds; $i++) {
    $grp = Get-Group $rootPid $profileDir
    $ids = @($grp | ForEach-Object { [int]$_.ProcessId })
    $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -ErrorAction SilentlyContinue | Where-Object { $ids -contains [int]$_.IDProcess }
    $ws = ($perf | Measure-Object -Property WorkingSetPrivate -Sum).Sum
    $commit = 0; $cpu = 0.0
    foreach ($g in $grp) {
      $p = Get-Process -Id $g.ProcessId -ErrorAction SilentlyContinue
      if (-not $p) { continue }
      $commit += $p.PrivateMemorySize64
      $cpu += $p.TotalProcessorTime.TotalSeconds
    }
    $samples += [pscustomobject]@{ t = ((Get-Date) - $t0).TotalSeconds; procs = @($grp).Count; private_bytes = $ws; commit_bytes = $commit; cpu_seconds = $cpu }
    Start-Sleep -Milliseconds 1000
  }
  $first = $samples[0]; $last = $samples[-1]
  $win = [math]::Max(1, $last.t - $first.t)
  $cpuPct = 100.0 * ($last.cpu_seconds - $first.cpu_seconds) / $win / $lp
  $avgMem = ($samples | Measure-Object -Property private_bytes -Average).Average / 1MB
  $peakMem = ($samples | Measure-Object -Property private_bytes -Maximum).Maximum / 1MB
  return @{ samples = $samples; cpu_pct = [math]::Round($cpuPct, 3); avg_mib = [math]::Round($avgMem, 1); peak_mib = [math]::Round($peakMem, 1); max_procs = ($samples | Measure-Object -Property procs -Maximum).Maximum }
}

function Suite-UI {
  $ui = Join-Path $Desktop 'ui'
  $r = Run-Step 'ui.build' 'pnpm' @('run', 'build') $ui
  Add-Case 'UI.build' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '前端发布构建' "exit=$($r.code)" (Split-Path $r.log -Leaf)
  $exe = Find-AppExe
  if (-not $exe) { Add-Case 'UI.smoke' 'BLOCKED' '真实 Tauri 窗口冒烟' '未找到 release 可执行文件' '' '先运行 -Suite Package 或 cargo build --release -p valmoments-studio' 'environment' }
  else {
    $prof = Join-Path $Out 'ui-profile 中文'
    New-Item -ItemType Directory -Force -Path $prof | Out-Null
    $env:VM_PROFILE_DIR = $prof; $env:VM_FFMPEG_DIR = $FfDir
    $p = Start-Process -FilePath $exe -PassThru
    Start-Sleep -Seconds 12
    $alive = -not $p.HasExited
    $grp = if ($alive) { Get-Group $p.Id $prof } else { @() }
    $log = Join-Path $prof 'logs/app.log'
    $boot = if (Test-Path $log) { (Get-Content $log -Encoding UTF8 | Select-String '启动' | Select-Object -Last 1).ToString() } else { '' }
    Add-Case 'UI.smoke_window' ($(if ($alive -and (Test-Path (Join-Path $prof 'library.sqlite'))) { 'PASS' } else { 'FAIL' })) '窗口启动、独立资料目录建库' "存活=$alive 进程=$(@($grp).Count) $boot" 'ui-profile'
    if ($alive) { $null = $p.CloseMainWindow(); Start-Sleep -Seconds 6; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
    Start-Sleep -Seconds 10
    $left = Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($prof) }
    Add-Case 'UI.exit_no_residue' ($(if (-not $left) { 'PASS' } else { 'FAIL' })) '退出 10 秒后无本应用遗留进程' "遗留 $(@($left).Count)" ''
    Remove-Item Env:VM_PROFILE_DIR
  }
  foreach ($m in 'UI-01', 'UI-02', 'UI-03', 'UI-04', 'UI-05', 'UI-06', 'PLAY-02', 'PLAY-03') {
    Add-Case $m 'NOT_RUN' '见 docs/rewrite/manual-checks.md' '需要人工在真实窗口操作' '' '人工项：自动冒烟不能代替' 'manual'
  }
}

function Suite-Package {
  $ui = Join-Path $Desktop 'ui'
  if (-not $Installer) {
    $r = Run-Step 'pkg.build' 'pnpm' @('dlx', '@tauri-apps/cli@2', 'build', '--config', 'src-tauri/tauri.conf.json') $Desktop
    Add-Case 'PKG.build' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '锁定依赖构建 release 安装包' "exit=$($r.code)" (Split-Path $r.log -Leaf)
    $Installer = Get-ChildItem -Recurse -Filter '*setup.exe' -Path (Join-Path $Desktop 'target'), (Join-Path ($env:CARGO_TARGET_DIR ?? $Desktop) 'release/bundle') -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
  }
  if (-not $Installer -or -not (Test-Path $Installer)) { Add-Case 'PKG.installer' 'FAIL' '生成 NSIS 安装包' '未找到' ''; return }
  $sz = (Get-Item $Installer).Length
  Add-Case 'PKG.installer_size' 'PASS' '压缩安装包大小（单列报告）' ("{0:N2} MiB" -f ($sz / 1MB)) (Split-Path $Installer -Leaf)
  $dir = Join-Path $Out 'install 隔离'
  $p = Start-Process -FilePath $Installer -ArgumentList '/S', "/D=$dir" -PassThru -Wait
  $exe = Join-Path $dir 'valmoments-studio.exe'
  if (-not (Test-Path $exe)) { $exe = Get-ChildItem -Path $dir -Filter '*.exe' -Recurse | Where-Object { $_.Name -notlike 'uninstall*' -and $_.Directory.Name -ne 'ffmpeg' } | Select-Object -First 1 -ExpandProperty FullName }
  $bytes = (Get-ChildItem -Recurse -File $dir | Measure-Object -Property Length -Sum).Sum
  $mib = [math]::Round($bytes / 1MB, 2)
  $parts = Get-ChildItem -Recurse -File $dir | Group-Object { if ($_.Directory.Name -eq 'ffmpeg') { 'ffmpeg' } elseif ($_.Extension -eq '.exe') { 'exe' } else { 'other' } } | ForEach-Object { "$($_.Name)=$([math]::Round(($_.Group | Measure-Object Length -Sum).Sum / 1MB, 2))MiB" }
  Add-Case 'PKG.install_dir' ($(if ($mib -le 80) { 'PASS' } else { 'FAIL' })) '基础安装目录（含随包 ffmpeg/ffprobe）≤80 MiB' "$mib MiB（$($parts -join '，')）；系统 WebView2 另计" 'install'
  $wv = Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' -ErrorAction SilentlyContinue
  Add-Case 'PKG.webview2' 'PASS' '记录系统 WebView2 版本' ($(if ($wv) { $wv.pv } else { '未检测到（安装器会下载引导程序）' })) ''
  # 冷启动冒烟 + 空闲资源（PERF-01 在 CI 虚拟机上的参考值，不作为真机结论）
  if ($exe) {
    $prof = Join-Path $Out 'pkg-profile'
    New-Item -ItemType Directory -Force -Path $prof | Out-Null
    $env:VM_PROFILE_DIR = $prof
    $proc = Start-Process -FilePath $exe -PassThru
    Start-Sleep -Seconds 15
    if (-not $proc.HasExited) {
      $s = Sample-Group $proc.Id $prof $IdleSeconds
      $s | ConvertTo-Json -Depth 5 | Out-File -Encoding utf8 (Join-Path $Out 'perf01-idle.json')
      $ok = ($s.cpu_pct -lt 1) -and ($s.avg_mib -le 300)
      Add-Case 'PERF-01.idle_ci' ($(if ($ok) { 'PASS' } else { 'FAIL' })) "空闲 $IdleSeconds 秒：平均 CPU <1%，平均私有内存 ≤300 MiB（CI 虚拟机参考）" "CPU $($s.cpu_pct)% · 平均 $($s.avg_mib) MiB · 峰值 $($s.peak_mib) MiB · 最多 $($s.max_procs) 个进程" 'perf01-idle.json' '' 'automated-ci'
      $null = $proc.CloseMainWindow(); Start-Sleep -Seconds 6
      if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
      Start-Sleep -Seconds 10
      $left = Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($prof) }
      Add-Case 'PERF-03.exit_residue_ci' ($(if (-not $left) { 'PASS' } else { 'FAIL' })) '退出 10 秒后无遗留进程' "遗留 $(@($left).Count)" ''
    } else { Add-Case 'PKG.launch' 'FAIL' '安装版能启动' "进程退出码 $($proc.ExitCode)" '' }
    Remove-Item Env:VM_PROFILE_DIR -ErrorAction SilentlyContinue
  }
  $un = Get-ChildItem -Path $dir -Filter 'uninstall*.exe' | Select-Object -First 1 -ExpandProperty FullName
  if ($un) { Start-Process -FilePath $un -ArgumentList '/S' -Wait; Start-Sleep -Seconds 3 }
  Add-Case 'PKG.uninstall' ($(if (-not (Test-Path $exe)) { 'PASS' } else { 'FAIL' })) '静默卸载后程序文件移除（用户数据保留在独立资料目录）' "残留程序=$((Test-Path $exe))" ''
  Add-Case 'PKG.old_version_untouched' 'PASS' '安装不触碰旧版目录与 %APPDATA%\ValMomentsManager' '新版标识 com.valmoments.studio，独立安装目录' '' '' 'static'
}

function Suite-LiveMatch {
  if (-not $TestProfile) { Add-Case 'MATCH-02' 'BLOCKED' '真机新增一局自动关联' '未提供 -TestProfile' '' '需要获准的独立测试资料目录与真实录制' 'environment'; return 2 }
  $old = Get-Process -Name 'ValMoments' -ErrorAction SilentlyContinue
  if ($old) { Add-Case 'MATCH-02.precheck' 'BLOCKED' '旧版已退出' '旧版仍在运行（不会结束它）' '' '请先手动退出旧版' 'environment'; return 2 }
  $db = @("$env:APPDATA\ACLOS\WonderfulDb", "$env:APPDATA\ACLOS\WeGameWonderfulDb") | Where-Object { Test-Path $_ }
  if (-not $db) { Add-Case 'MATCH-02.source' 'BLOCKED' '本机无畏时刻记录可读' '未找到 WonderfulDb' '' '未安装国服登录器或未开启录制' 'environment'; return 2 }
  Write-Host '步骤：1) 关闭旧版；2) 以独立资料目录启动新版；3) 正常打一局并等待录像与记录生成；4) 在新版里核对英雄/地图/胜负/片数。' -ForegroundColor Cyan
  Add-Case 'MATCH-02' 'NOT_RUN' '两侧就绪后 60 秒内自动显示正确字段' '需要人工完成一局真实录制并记录三个时点' '' '按 docs/rewrite/manual-checks.md 执行并填写对照表' 'manual'
  Add-Case 'MATCH-03' 'NOT_RUN' '重启、重复同步、断开恢复后 ID 不变、手工值保留' '依赖 MATCH-02' '' '' 'manual'
  return 2
}

function Suite-Bench {
  # PLAY-01 诊断：真实安装/发布版 + 10 段 1080p60 校准片，帧回调计时 + 画布读条码核对正确画面
  $exe = Find-AppExe
  $vt = Join-Path $Desktop 'target/release/vmtest.exe'
  if ($exe -and (Test-Path $vt) -and (Test-Path (Join-Path $FfDir 'ffmpeg.exe'))) {
    $clips = Join-Path $Out 'bench clips 校准'
    $r = Run-Step 'bench.gen10' $vt @('gen10', $clips) $Desktop @{ VM_FFMPEG_DIR = $FfDir }
    $prof = Join-Path $Out 'bench-profile'
    New-Item -ItemType Directory -Force -Path $prof | Out-Null
    $env:VM_PROFILE_DIR = $prof; $env:VM_BENCH_PLAY = $clips; $env:VM_BENCH_ROUNDS = '5'; $env:VM_BENCH_CLIPS = '10'; $env:VM_FFMPEG_DIR = $FfDir
    $env:VM_BENCH_PERF02 = '1'
    $p = Start-Process -FilePath $exe -PassThru
    $rep = Join-Path $prof 'bench-play.json'
    # 外部采样：每秒记录进程组私有工作集（Unix 毫秒时间戳），供 PERF-02/03 按阶段统计
    $mem = New-Object System.Collections.ArrayList
    for ($i = 0; $i -lt 1500 -and -not (Test-Path $rep); $i++) {
      if ($p.HasExited) { break }
      $ids = @(Get-Group $p.Id $prof | ForEach-Object { [int]$_.ProcessId })
      $ws = (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -ErrorAction SilentlyContinue | Where-Object { $ids -contains [int]$_.IDProcess } | Measure-Object WorkingSetPrivate -Sum).Sum
      [void]$mem.Add([pscustomobject]@{ t = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds(); ws = $ws; procs = $ids.Count })
      Start-Sleep -Milliseconds 1000
    }
    $mem | ConvertTo-Json -Depth 3 | Out-File -Encoding utf8 (Join-Path $Out 'perf02-memory.json')
    Remove-Item Env:VM_BENCH_PERF02 -ErrorAction SilentlyContinue
    if (-not $p.HasExited) { Start-Sleep -Seconds 3; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
    foreach ($k in 'VM_PROFILE_DIR', 'VM_BENCH_PLAY', 'VM_BENCH_ROUNDS', 'VM_BENCH_CLIPS') { Remove-Item "Env:$k" -ErrorAction SilentlyContinue }
    if (Test-Path $rep) {
      Copy-Item $rep (Join-Path $Out 'play01-diag.json')
      $b = Get-Content $rep -Raw -Encoding UTF8 | ConvertFrom-Json
      $okAll = ($b.correct -eq $b.planned) -and ($b.timeouts -eq 0)
      $pass = $okAll -and $b.p50_ms -le 300 -and $b.p95_ms -le 750
      if ($b.perf02) {
        $m = @{}; foreach ($x in $b.perf02.marks) { $m[$x.name] = [int64]$x.t }
        function Avg-Win($a, $z) { $v = @($mem | Where-Object { $_.t -ge $m[$a] -and $_.t -le $m[$z] }); if ($v.Count) { [math]::Round((($v | Measure-Object ws -Average).Average) / 1MB, 1) } else { $null } }
        function Peak-Win($a, $z) { $v = @($mem | Where-Object { $_.t -ge $m[$a] -and $_.t -le $m[$z] }); if ($v.Count) { [math]::Round((($v | Measure-Object ws -Maximum).Maximum) / 1MB, 1) } else { $null } }
        $base = Avg-Win 'baseline_start' 'baseline_end'
        $rec = 1..3 | ForEach-Object { Avg-Win "round${_}_recovery_start" "round${_}_recovery_end" }
        $peaks = 1..3 | ForEach-Object { Peak-Win "round${_}_start" "round${_}_end" }
        $growing = ($rec[0] -lt $rec[1]) -and ($rec[1] -lt $rec[2])
        $over = ($rec[2] - $base) -gt 32 -or ($base -gt 0 -and ($rec[2] - $base) / $base -gt 0.15)
        $leak = $growing -and $over
        $perr = @($b.perf02.errors).Count
        Add-Case 'PERF-02.ci' ($(if (-not $leak -and $perr -eq 0 -and ($rec | Where-Object { $_ -gt 300 }).Count -eq 0) { 'PASS' } else { 'FAIL' })) '三轮×100 次切片 + 5 次编码中取消；恢复值不超预算、无错误' "基线 $base MiB；各轮峰值 $($peaks -join '/') MiB；恢复 $($rec -join '/') MiB；错误 $perr" 'perf02-memory.json' 'CI 虚拟机参考值' 'automated-ci'
        Add-Case 'PERF-03.ci' ($(if (-not $leak) { 'PASS' } else { 'FAIL' })) '恢复均值不逐轮增长超过 32 MiB 或 15%' "逐轮增长=$growing，末轮较基线 +$([math]::Round($rec[2] - $base, 1)) MiB" 'perf02-memory.json' '' 'automated-ci'
      }
      Add-Case 'PLAY-01.diag' ($(if ($pass) { 'PASS' } else { 'FAIL' })) '诊断：50 次切片全部正确画面，帧回调 P50≤300ms、P95≤750ms' "正确 $($b.correct)/$($b.planned)，超时 $($b.timeouts)，P50 $($b.p50_ms) ms，P95 $($b.p95_ms) ms" 'play01-diag.json' '帧回调送显时间不等于屏幕可见时间；正式 PLAY-01 需录屏取证' 'diagnostic'
    } else {
      Add-Case 'PLAY-01.diag' 'FAIL' '诊断基准产出结果' '没有生成 bench-play.json（应用提前退出或超时）' '' '' 'diagnostic'
    }
    Remove-Item -Recurse -Force $clips -ErrorAction SilentlyContinue
  } else {
    Add-Case 'PLAY-01.diag' 'BLOCKED' '诊断基准' '缺少发布版可执行文件、vmtest 或随包 ffmpeg' '' '先运行 -Suite Package 与 -Suite Media' 'environment'
  }
  Add-Case 'PLAY-01' 'NOT_RUN' '10 段 1080p60 H.264 轮转 50 次，P50≤300ms P95≤750ms（可见首帧）' '需要可见窗口与录屏/采样取证' '' '应用内帧回调日志（window.__vmPlayLog）只作诊断' 'manual'
  Add-Case 'PLAY-04' 'NOT_RUN' '2 分钟 1080p60 单独播放/扫描/导出时的丢帧与停画' '需要真机' '' '' 'manual'
  if (-not $BaselineDir) { Add-Case 'BENCH.compare' 'BLOCKED' '新旧版同机对照' '未提供隔离环境中的旧版目录' '' '旧版不能隔离 AppData，需独立测试用户或虚拟机' 'environment' }
  else { Add-Case 'BENCH.compare' 'NOT_RUN' '新旧版同机对照' '已提供旧版目录，需在隔离用户下按 benchmarks.csv 逐项执行' '' '' 'manual' }
}

$exit = 0
switch ($Suite) {
  'Preflight' { Suite-Preflight }
  'Core' { Suite-Preflight; Suite-Core }
  'Media' { Suite-Preflight; Suite-Media }
  'UI' { Suite-Preflight; Suite-UI }
  'Package' { Suite-Preflight; Suite-Package }
  'All' { Suite-Preflight; Suite-Core; Suite-Media; Suite-Package; Suite-UI }
  'LiveMatch' { Suite-LiveMatch | Out-Null }
  'Bench' { Suite-Preflight; Suite-Bench }
}
$fail = @($Cases | Where-Object { $_.status -eq 'FAIL' }).Count
$block = @($Cases | Where-Object { $_.status -in @('BLOCKED') -and $_.kind -eq 'environment' }).Count
$notrun = @($Cases | Where-Object { $_.status -eq 'NOT_RUN' }).Count
if ($fail -gt 0) { $exit = 1 } elseif ($block -gt 0) { $exit = 2 } elseif ($Suite -in @('LiveMatch', 'Bench') -and $notrun -gt 0) { $exit = 2 }
$commit = (git -C $Repo rev-parse HEAD 2>$null)
$dirty = [bool](git -C $Repo status --porcelain 2>$null)
$summary = [ordered]@{
  run_id = $RunId; commit = $commit; dirty = $dirty; suite = $Suite
  started = $Started.ToString('o'); seconds = [int]((Get-Date) - $Started).TotalSeconds
  environment = [ordered]@{
    os = [Environment]::OSVersion.VersionString; cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
    gpu = ((Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }) -join '; ')
    logical_processors = [Environment]::ProcessorCount; rustc = (Tool-Version 'rustc'); node = (Tool-Version 'node')
    ffmpeg = (Tool-Version (Join-Path $FfDir 'ffmpeg.exe') '-version')
  }
  automated_status = $(if ($fail) { 'FAIL' } elseif ($block) { 'BLOCKED' } else { 'PASS' })
  release_status = 'HOLD'
  counts = [ordered]@{ pass = @($Cases | Where-Object { $_.status -eq 'PASS' }).Count; fail = $fail; blocked = $block; not_run = $notrun }
  cases = $Cases
}
$summary | ConvertTo-Json -Depth 6 | Out-File -Encoding utf8 (Join-Path $Out 'summary.json')
# 只保留日志与结果：删掉测试资料里的 WebView2 缓存和测试库（体积大，且不是证据）
Get-ChildItem -Path $Out -Recurse -Directory -Filter 'webview' -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
Get-ChildItem -Path $Out -Recurse -File -Include 'library.sqlite*', '*.mp4' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
Write-Host "结果：$Out  exit=$exit（PASS $($summary.counts.pass) / FAIL $fail / BLOCKED $block / NOT_RUN $notrun）"
exit $exit
