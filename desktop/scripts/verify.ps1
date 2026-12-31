<#
.SYNOPSIS
  ValMoments Studio 独立复测入口。从仓库根目录或 desktop 目录调用均可，支持含空格和中文的路径。

.EXAMPLE
  ./desktop/scripts/verify.ps1 -Suite Preflight
  ./desktop/scripts/verify.ps1 -Suite Core          # -Group 是 -Suite 的别名，两者等价
  ./desktop/scripts/verify.ps1 -Suite LiveMatch -TestProfile "D:\VM 测试资料"
  ./desktop/scripts/verify.ps1 -Suite GateSelfTest  # 失败注入自检：证明本脚本与 CI 能识别失败

.NOTES
  需要 PowerShell 7（pwsh）。参数拼错（未知参数或未知 Suite）在执行任何动作前报错退出，不会意外运行 All。
  退出码（只看「自动必测项」）：
    0  全部自动必测项 PASS；
    1  有断言或构建失败（失败优先）；
    2  环境缺失、必测证据缺失或必测项未执行（BLOCKED / NOT_RUN），结论 HOLD。
  人工项（kind=manual / live）与诊断项单列，不影响退出码，也永远不会被写成 PASS；未经人工确认不得放行。
  summary.json 给出三种结论：build_status（构建）、automated_status（自动用例）、release_status（正式替换，恒为 HOLD，由人工评审决定）。
  每次运行生成独立的 artifacts/verify/<run-id>/（run-id = 时间 + 套件 + 随机串），不复用上一次的结果。
  失败注入（只在测试副本中生效）：环境变量 VM_VERIFY_INJECT = fail_assert | missing_dep | zero_videos | missing_sample | missing_cancel |
  missing_switch | missing_mem_window | wrong_frame | one_clip_50 | duplicate_fill | negative_ms |
  duplicate_cancel | missing_ws | missing_peak_window | short_dense_window | switch_missing_ms | switch_string_ms |
  switch_zero_ms | switch_negative_ms | switch_huge_ms | switch_wrong_frame_ok | switch_dup_seq | switch_seq_out_of_range |
  play_missing_ms | play_string_ms | play_zero_ms | play_frame_8 | play_clip_swapped | switch_opened_wrong |
  switch_mapping_shift | switch_missing_opened | switch_missing_clip_id | reuse_recovery_window | truncate_peak_half |
  dense_duplicate_times | duplicate_mark。
#>
[CmdletBinding(PositionalBinding = $false)]
param(
  [ValidateSet('Preflight', 'Core', 'Media', 'UI', 'Package', 'All', 'LiveMatch', 'LiveMatchRecheck', 'Bench', 'BenchAnalyze', 'GateSelfTest')]
  [Alias('Group')]
  [string]$Suite = 'All',
  [string]$TestProfile = '',
  [string]$Installer = '',
  [int]$IdleSeconds = 60,
  [string]$BenchInput = '',
  [int]$LiveMinutes = 30
)
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}
# PowerShell 默认接受参数名前缀（-Suit 会被当成 -Suite）。这里只认完整参数名与别名，其余一律在执行前拒绝。
$AllowedParams = @('Suite', 'Group', 'TestProfile', 'Installer', 'IdleSeconds', 'BenchInput', 'LiveMinutes', 'Verbose', 'Debug', 'ErrorAction', 'WarningAction',
  'InformationAction', 'ErrorVariable', 'WarningVariable', 'InformationVariable', 'OutVariable', 'OutBuffer', 'PipelineVariable', 'ProgressAction',
  'NoProfile', 'NoLogo', 'NonInteractive', 'File', 'Command', 'ExecutionPolicy', 'WorkingDirectory', 'Login', 'MTA', 'STA')
$rawArgs = @([Environment]::GetCommandLineArgs())
if ($MyInvocation.Line) { $rawArgs += ($MyInvocation.Line -split '\s+') }
foreach ($t in $rawArgs) {
  if ($t -cmatch '^-{1,2}([A-Za-z][A-Za-z]*):?$' -and -not ($AllowedParams -contains $Matches[1])) {
    [Console]::Error.WriteLine("verify.ps1：未知参数 $t（只接受完整参数名：-Suite/-Group、-TestProfile、-Installer、-IdleSeconds、-BenchInput、-LiveMinutes）。未执行任何测试。")
    exit 2
  }
}
$Desktop = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Repo = (Resolve-Path (Join-Path $Desktop '..')).Path
$Rand = -join ((48..57) + (97..102) | Get-Random -Count 6 | ForEach-Object { [char]$_ })
$RunId = (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + $Suite.ToLower() + '-' + $Rand
$Out = Join-Path $Desktop "artifacts/verify/$RunId"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Cases = New-Object System.Collections.ArrayList
$Expected = New-Object System.Collections.ArrayList   # 本次必须出现的自动用例 ID（缺一个即 NOT_RUN）
$Started = Get-Date
$Inject = "$env:VM_VERIFY_INJECT"
$OnWindows = $IsWindows -or ($PSVersionTable.PSEdition -eq 'Desktop')
$ExeSuffix = if ($OnWindows) { '.exe' } else { '' }
$FfDir = Join-Path $Desktop 'ffmpeg-bin'
$Target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Desktop 'target' }

. (Join-Path $PSScriptRoot 'case-merge.ps1')
function Add-Case([string]$id, [string]$status, [string]$expected, [string]$actual, [string]$evidence = '', [string]$reason = '', [string]$kind = 'automated', $metrics = $null) {
  $c0 = [ordered]@{ id = $id; status = $status; expected = $expected; actual = $actual; evidence = $evidence; reason = $reason; kind = $kind }
  if ($null -ne $metrics) { $c0['metrics'] = $metrics }
  # 同一 ID 再次出现（如全量里 ignored、--ignored 单跑又出结果）时合并为一条：FAIL > BLOCKED > PASS > NOT_RUN（见 case-merge.ps1）
  $m = Add-MergedCase $Cases $c0
  $c = @{ PASS = 'Green'; FAIL = 'Red'; BLOCKED = 'Yellow'; NOT_RUN = 'DarkYellow' }[$m.status]
  $tag = if (-not [object]::ReferenceEquals($m, $c0)) { "（与先前结果合并为 $($m.status)）" } else { '' }
  Write-Host ("[{0}] {1}: {2}{3}" -f $status, $id, $actual, $tag) -ForegroundColor $c
}
function Expect([string[]]$ids) { foreach ($i in $ids) { if (-not $Expected.Contains($i)) { [void]$Expected.Add($i) } } }
function Has-Tool([string]$t) {
  if ($Inject -eq 'missing_dep' -and $t -in @('cargo', 'rustc')) { return $false }
  return [bool](Get-Command $t -ErrorAction SilentlyContinue)
}
function Tool-Version([string]$exe, [string]$arg = '--version') {
  if (-not (Test-Path $exe) -and -not (Has-Tool $exe)) { return $null }
  try { return ((& $exe $arg 2>&1 | Select-Object -First 1) | Out-String).Trim() } catch { return $null }
}
function Block-All([string[]]$ids, [string]$why) {
  foreach ($i in $ids) { Add-Case $i 'BLOCKED' '可执行' '环境缺失，未执行' '' $why 'environment' }
}

function Run-Step([string]$id, [string]$cmd, [string[]]$argv, [string]$cwd = $Desktop, [hashtable]$envs = @{}) {
  $log = Join-Path $Out ("$id.log" -replace '[^\w\.\-]', '_')
  $t0 = Get-Date
  $old = @{}
  foreach ($k in $envs.Keys) { $old[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $envs[$k]) }
  $code = 0
  try {
    Push-Location $cwd
    $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
    & $cmd @argv *>&1 | ForEach-Object { "$_" } | Tee-Object -FilePath $log | Out-Null
    $code = $LASTEXITCODE
    $ErrorActionPreference = $prev
  } catch {
    "$_" | Out-File -Append -Encoding utf8 $log
    $code = 99
  } finally {
    Pop-Location
    foreach ($k in $envs.Keys) { [Environment]::SetEnvironmentVariable($k, $old[$k]) }
  }
  if ($null -eq $code) { $code = 0 }
  if (-not (Test-Path $log)) { New-Item -ItemType File -Path $log | Out-Null }
  $sec = [int]((Get-Date) - $t0).TotalSeconds
  # 日志末尾固定写命令与退出码：没有输出的成功命令（例如 cargo fmt --check）也有可核对的内容
  Add-Content -Encoding utf8 $log ("[verify] {0} {1} exit={2} {3}s" -f $cmd, ($argv -join ' '), $code, $sec)
  Add-Content (Join-Path $Out 'commands.txt') ("{0}`t{1} {2}`texit={3}`t{4}s" -f $id, $cmd, ($argv -join ' '), $code, $sec)
  return @{ code = $code; log = $log; sec = $sec }
}

function Import-Cases([string]$json, [string]$prefix = '') {
  if (-not (Test-Path $json)) { return $false }
  $m = Get-Content $json -Raw -Encoding UTF8 | ConvertFrom-Json
  foreach ($c in @($m.cases)) {
    $kind = if ($c.kind) { $c.kind } else { 'automated' }
    # 证据写成相对本次运行目录的精确路径（台账按这个路径绑定附件，不按文件名查找）
    $rel = [System.IO.Path]::GetRelativePath((Resolve-Path $Out).Path, (Resolve-Path $json).Path) -replace '\\', '/'
    Add-Case ($prefix + $c.id) $c.status $c.expected $c.actual $rel $c.reason $kind $c.metrics
  }
  return $true
}

# ---------------------------------------------------------------- Preflight
function Suite-Preflight {
  foreach ($t in @('cargo', 'rustc', 'node', 'pnpm')) {
    $v = if (Has-Tool $t) { Tool-Version $t } else { $null }
    if ($v) { Add-Case "PRE.$t" 'PASS' "$t 可用" $v '' '' 'environment' } else { Add-Case "PRE.$t" 'BLOCKED' "$t 可用" '未找到' '' "缺少 $t；请按 docs/rewrite/BUILD.md 准备环境" 'environment' }
  }
  $raw = Get-Content (Join-Path $Desktop 'rust-toolchain.toml') -Raw
  $m = [regex]::Match($raw, 'channel = "([^"]+)"')
  Add-Case 'PRE.toolchain' ($(if ($m.Success) { 'PASS' } else { 'FAIL' })) '锁定 Rust 工具链' ($(if ($m.Success) { $m.Groups[1].Value } else { '未锁定' })) '' '' 'environment'
  foreach ($f in @('Cargo.lock', 'ui/pnpm-lock.yaml')) {
    Add-Case "PRE.lock.$f" ($(if (Test-Path (Join-Path $Desktop $f)) { 'PASS' } else { 'FAIL' })) '锁文件存在' $f '' '' 'environment'
  }
  $ff = Join-Path $FfDir "ffmpeg$ExeSuffix"; $fp = Join-Path $FfDir "ffprobe$ExeSuffix"
  if ((Test-Path $ff) -and (Test-Path $fp)) {
    Add-Case 'PRE.ffmpeg' 'PASS' 'desktop/ffmpeg-bin 下有 ffmpeg/ffprobe' (Tool-Version $ff '-version') '' '' 'environment'
  } else {
    Add-Case 'PRE.ffmpeg' 'BLOCKED' 'desktop/ffmpeg-bin 下有 ffmpeg/ffprobe' '缺失' '' '先运行 tools/ffmpeg/build_ffmpeg_win.sh 或下载 CI 产物 ffmpeg-win' 'environment'
  }
}

# ---------------------------------------------------------------- Core：Rust 逐条测试 + 前端检查
# 逐条记录 cargo test 的每个测试（TEST.<crate>.<路径>），台账按具体测试名引用，不再用一个总退出码代表全部。
function Parse-CargoTests([string]$log) {
  $crate = '?'
  $n = 0
  foreach ($raw in Get-Content $log -Encoding UTF8) {
    $line = $raw -replace "\x1b\[[0-9;]*m", ''
    $mm = [regex]::Match($line, 'Running .*[\\/](\w+?)-[0-9a-f]{16}(?:\.exe)?\)')
    if ($mm.Success) { $crate = $mm.Groups[1].Value -replace '_', '-'; continue }
    $t = [regex]::Match($line, '^test (\S+) \.\.\. (ok|FAILED|ignored)')
    if ($t.Success) {
      $st = @{ ok = 'PASS'; FAILED = 'FAIL'; ignored = 'NOT_RUN' }[$t.Groups[2].Value]
      Add-Case "TEST.$crate.$($t.Groups[1].Value)" $st 'cargo test 断言全部成立' $t.Groups[2].Value (Split-Path $log -Leaf)
      $n++
    }
  }
  return $n
}

function Suite-Core {
  Expect @('CORE.fmt', 'CORE.clippy', 'CORE.cargo_test', 'CORE.ui_typecheck', 'CORE.ui_tests')
  if (-not (Has-Tool 'cargo')) { Block-All @('CORE.fmt', 'CORE.clippy', 'CORE.cargo_test') '缺少 cargo（Rust 工具链）' }
  else {
    if ($Inject -eq 'fail_assert') {
      # 注入：只跑 vm-core（其中一条测试在 VM_INJECT_FAIL=1 时必然失败），验证失败能被识别
      Add-Case 'CORE.fmt' 'NOT_RUN' 'cargo fmt' '失败注入模式跳过' '' '' 'automated'
      Add-Case 'CORE.clippy' 'NOT_RUN' 'clippy' '失败注入模式跳过' '' '' 'automated'
      $r = Run-Step 'core.test' 'cargo' @('test', '-p', 'vm-core') $Desktop @{ VM_INJECT_FAIL = '1' }
    } else {
      $r = Run-Step 'core.fmt' 'cargo' @('fmt', '--all', '--check')
      Add-Case 'CORE.fmt' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) 'cargo fmt 无差异' "exit=$($r.code)" (Split-Path $r.log -Leaf)
      $r = Run-Step 'core.clippy' 'cargo' @('clippy', '-p', 'vm-core', '-p', 'vm-library', '-p', 'vm-media', '-p', 'vm-jobs', '-p', 'vmtest', '--', '-D', 'clippy::correctness')
      Add-Case 'CORE.clippy' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) 'clippy 无正确性错误' "exit=$($r.code)" (Split-Path $r.log -Leaf)
      $r = Run-Step 'core.test' 'cargo' @('test', '-p', 'vm-core', '-p', 'vm-library', '-p', 'vm-media', '-p', 'vm-jobs', '-p', 'vmtest', '--', '--test-threads=2') $Desktop @{ VM_ALLOW_PATH_FFMPEG = '' }
    }
    $n = Parse-CargoTests $r.log
    $code = $r.code
    if (-not $Inject) {
      # 第六轮：桌面命令层实测（不起窗口，调用 save_project_inner / open_autosave_inner / reconnect_media_inner）
      # 第七轮：审核包 review6_rc 四项原样并入，另加 W1/W3/W4/W5 命令层用例；W5 视频闭环用随包 ffmpeg（缺失即失败，不跳过）
      $cmdTests = @('TEST.valmoments-studio.commands::tests::cmd_v1_restored_draft_does_not_overwrite_other_project',
        'TEST.valmoments-studio.commands::tests::cmd_v2_v3_reconnect_token_and_rollback',
        'TEST.valmoments-studio.commands::tests::review6_rc_good_control',
        'TEST.valmoments-studio.commands::tests::review6_rc_release_failure',
        'TEST.valmoments-studio.commands::tests::review6_rc_indexed_during_prompt',
        'TEST.valmoments-studio.commands::tests::review6_rc_mismatch_swapped',
        'TEST.valmoments-studio.commands::tests::cmd_w1_open_pending_and_in_memory_restore_never_overwrite_changed_base',
        'TEST.valmoments-studio.commands::tests::cmd_w3_save_not_restored_is_reported_and_retry_succeeds',
        'TEST.valmoments-studio.commands::tests::cmd_w4_commit_failure_keeps_session_connection_and_retry',
        'TEST.valmoments-studio.commands::tests::cmd_w5_mismatch_and_stale_share_one_token_flow',
        'TEST.valmoments-studio.commands::tests::cmd_w5_two_decodable_videos_probe_reconnect_undo_save_export',
        'TEST.valmoments-studio.commands::tests::cmd_w5_confirm_token_expires_after_10_minutes',
        # 第七轮批次 3：C 应用级导出链路（选片→队列→工作线程→校验→发布→历史→重启/重开、画幅矩阵、异常）与 B 工作台贯通矩阵、击杀速剪补选
        'TEST.valmoments-studio.commands::tests_c::cmd_c_export_chain_frames_history_restart_reopen',
        'TEST.valmoments-studio.commands::tests_c::cmd_c_aspect_matrix_original_contain_stretch_quicksar',
        'TEST.valmoments-studio.commands::tests_c::cmd_c_export_exceptions_swap_cancel_samename_busy_diskfull_restart_retry',
        'TEST.valmoments-studio.commands::tests_b::cmd_b_workbench_flow_matrix',
        'TEST.valmoments-studio.commands::tests_b::cmd_b_kills_template_insufficient_supplement_lock_batch_undo_reopen')
      Expect $cmdTests
      # 第七轮 A：查询 request_id 与后端三段耗时（在上面的 Rust 全量测试里运行）
      Expect @('TEST.vm-library.search::tests::a_search_json_echoes_request_id_and_three_timings', 'TEST.vmtest.searchtrace::tests::a_trace_per_request_ids_segments_and_percentiles')
      # 第七轮 W3：审核包的 Windows 真实文件锁回滚用例（cfg(windows)，在上面的 Rust 全量测试里运行）
      Expect @('TEST.vm-library.workspace::tests::review6_rollback_locked_target_reports_truth')
      # 第七轮 W6：合法场景清单 / 双端共用向量 / 应用侧协议声明（在上面的 Rust 全量测试里运行）
      Expect @('TEST.vmtest.bench::tests::w6_shared_vectors_reject_with_expected_reason', 'TEST.vmtest.bench::tests::w6_scenario_matches_constants',
        'TEST.vmtest.bench::tests::w6_app_bench_declares_protocol_and_switch_frame')
      $r2 = Run-Step 'core.cmd_test' 'cargo' @('test', '-p', 'valmoments-studio', '--bin', 'valmoments-studio', '--', 'commands::tests', '--test-threads=1') $Desktop @{ VM_FFMPEG_DIR = $FfDir }
      $n += Parse-CargoTests $r2.log
      if ($r2.code -ne 0) { $code = $r2.code }
      # 第七轮 D：最小化挂起的逐步记录（状态机与记录；Windows 另跑真实 TrySuspend 回调对象的 HRESULT/结果回传）
      $mtTests = @('TEST.valmoments-studio.memtrim::tests::d_every_call_and_async_result_recorded',
        'TEST.valmoments-studio.memtrim::tests::d_failures_recorded_and_show_retried_on_next_event',
        'TEST.valmoments-studio.memtrim::tests::d_suspend_rejected_and_sync_failure_recorded',
        'TEST.valmoments-studio.memtrim::tests::d_rollback_switch_and_rapid_toggle',
        'TEST.valmoments-studio.memtrim::tests::d_log_file_and_ring_cap')
      if ($OnWindows) { $mtTests += 'TEST.valmoments-studio.memtrim::tests::d_win_trysuspend_handler_reports_hresult_and_result' }
      Expect $mtTests
      $r5 = Run-Step 'core.memtrim_test' 'cargo' @('test', '-p', 'valmoments-studio', '--bin', 'valmoments-studio', '--', 'memtrim::tests', '--test-threads=1') $Desktop
      $n += Parse-CargoTests $r5.log
      if ($r5.code -ne 0) { $code = $r5.code }
      # 第七轮 W3：审核包跨卷用例（默认 ignored）。CI 的 RUNNER_TEMP 与系统临时目录在不同盘时才能运行；同盘则如实记 BLOCKED
      $xv = 'TEST.vm-library.workspace::tests::review6_cross_volume_db_rollback'
      $sysTmp = [IO.Path]::GetTempPath()
      if ($env:RUNNER_TEMP -and ([IO.Path]::GetPathRoot($env:RUNNER_TEMP) -ne [IO.Path]::GetPathRoot($sysTmp))) {
        Expect @($xv)
        $vol = Join-Path $env:RUNNER_TEMP 'vm-review-volume'
        New-Item -ItemType Directory -Force $vol | Out-Null
        $r3 = Run-Step 'core.cross_volume' 'cargo' @('test', '-p', 'vm-library', '--lib', 'review6_cross_volume_db_rollback', '--', '--ignored', '--nocapture', '--test-threads=1') $Desktop @{ VM_REVIEW_VOLUME = $vol }
        $n += Parse-CargoTests $r3.log
        if ($r3.code -ne 0) { $code = $r3.code }
      } else {
        Add-Case $xv 'BLOCKED' '另一卷上可写的临时目录' "系统临时目录 $sysTmp 与 RUNNER_TEMP 同盘或未设置" '' '设置 VM_REVIEW_VOLUME 为另一卷目录后手动运行' 'environment'
      }
    }
    $failed = @($Cases | Where-Object { $_.id -like 'TEST.*' -and $_.status -eq 'FAIL' }).Count
    $ok = ($code -eq 0) -and ($n -gt 0) -and ($failed -eq 0)
    Add-Case 'CORE.cargo_test' ($(if ($ok) { 'PASS' } else { 'FAIL' })) 'Rust 单元与集成测试全部通过（逐条见 TEST.*）' "exit=$code，解析到 $n 条，失败 $failed 条" (Split-Path $r.log -Leaf)
  }
  if ($Inject) { Add-Case 'CORE.ui_typecheck' 'NOT_RUN' '前端类型检查' '失败注入模式跳过' '' '' 'automated'; Add-Case 'CORE.ui_tests' 'NOT_RUN' '前端单测' '失败注入模式跳过' '' '' 'automated'; return }
  if (-not (Has-Tool 'pnpm')) { Block-All @('CORE.ui_typecheck', 'CORE.ui_tests') '缺少 pnpm/Node'; return }
  $ui = Join-Path $Desktop 'ui'
  $r = Run-Step 'ui.install' 'pnpm' @('install', '--frozen-lockfile') $ui
  if ($r.code -ne 0) { Add-Case 'CORE.ui_typecheck' 'FAIL' '锁定依赖安装' "exit=$($r.code)" (Split-Path $r.log -Leaf); Add-Case 'CORE.ui_tests' 'NOT_RUN' '前端单测' '依赖安装失败' ''; return }
  $r = Run-Step 'ui.check' 'pnpm' @('run', 'check') $ui
  Add-Case 'CORE.ui_typecheck' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '前端类型检查无错误' "exit=$($r.code)" (Split-Path $r.log -Leaf)
  $r = Run-Step 'ui.test' 'pnpm' @('run', 'test') $ui
  Add-Case 'CORE.ui_tests' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '前端单元测试通过' "exit=$($r.code)" (Split-Path $r.log -Leaf)
}

# ---------------------------------------------------------------- Media
$MediaRequired = @('SRC-a', 'SRC-b', 'SRC-c', 'MED-03.audio_frames_pre_encode', 'MED-03.silence_frames', 'MED-03.output_stream', 'R8.verify_sar_and_seams',
  'R8.verify_detects_mid_corruption', 'MED-03.every_frame_source', 'MED-03.cut_indices', 'MED-01.stretch_circle_ratio', 'MED-01.native169_not_restretched',
  'MED-01.four_corners', 'MED-05.av_sync_manual', 'MED-05.no_residual_in_silence', 'MED-05.encoded_audio_length', 'B6.variant_29s', 'B6.original_unchanged',
  'B6.c_first_silent_open', 'MED-04.template_18s', 'MED-01.contain_bars', 'MED-01.single_stretch_a', 'MED-01.single_stretch_b', 'VM-07.quick_sar',
  'MED-01.rotation', 'MED-01.nonsquare_once', 'R8.original_nonsquare', 'R8.original_16x10_resized', 'MED-05.late_and_short_audio', 'MED-02.g', 'MED-02.h',
  'MED-06.cancel', 'MED-06.disk_full', 'MED-06.missing_source', 'MED-06.encoder_failure', 'MED-06.name_conflict', 'MED-06.sources_untouched', 'VM-22.encoder_probe_ran',
  'BENCH.query_10k', 'BENCH.query_1k', 'S3.stable_control', 'S3.swap_before_queue', 'S3.swap_before_read', 'S3.swap_during_encode', 'S3.rewrite_during_encode',
  'T2.legacy_retry_no_guards', 'T2.partial_multi_source_guards', 'T2.malformed_guards', 'T2.current_retry_control')

function Build-Vmtest {
  $exe = Join-Path $Target "release/vmtest$ExeSuffix"
  if (-not (Has-Tool 'cargo')) { return $(if (Test-Path $exe) { $exe } else { $null }) }
  $r = Run-Step 'vmtest.build' 'cargo' @('build', '--release', '-p', 'vmtest')
  if ($r.code -ne 0) { Add-Case 'VMTEST.build' 'FAIL' '构建 vmtest' "exit=$($r.code)" (Split-Path $r.log -Leaf); return $null }
  return $(if (Test-Path $exe) { $exe } else { $null })
}

function Suite-Media {
  Expect $MediaRequired
  if (-not (Test-Path (Join-Path $FfDir "ffmpeg$ExeSuffix"))) { Block-All $MediaRequired '缺 desktop/ffmpeg-bin（随包媒体工具）'; return }
  $vt = Build-Vmtest
  if (-not $vt) { Block-All $MediaRequired '缺少 vmtest（需要 cargo 构建）'; return }
  $work = Join-Path $Out 'media work 测试'
  $r = Run-Step 'media.run' $vt @('media', $work, $Out) $Desktop @{ VM_FFMPEG_DIR = $FfDir }
  if (-not (Import-Cases (Join-Path $Out 'media-cases.json'))) { Add-Case 'MEDIA.run' 'FAIL' 'Media 组输出结果' "exit=$($r.code)，无结果文件" (Split-Path $r.log -Leaf) }
  Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
  $r = Run-Step 'bench.search10k' $vt @('search10k', $Out) $Desktop
  $j = Join-Path $Out 'search10k.json'
  if (Test-Path $j) {
    $q = Get-Content $j -Raw | ConvertFrom-Json
    # 次数从结构化原始记录取（逐次耗时数组），不从描述字符串推断
    $raw = @($q.samples_ms)
    $valid = @($raw | Where-Object { $_ -is [double] -or $_ -is [int] -or $_ -is [long] -or $_ -is [decimal] } | Where-Object { $_ -gt 0 })
    $m = [ordered]@{ unit = '次'; planned = 50; received = $raw.Count; valid = $valid.Count; failed = $raw.Count - $valid.Count; missing = [math]::Max(0, 50 - $raw.Count)
      p50_ms = $q.p50_ms; p95_ms = $q.p95_ms; source = 'search10k.json:samples_ms' }
    Add-Case 'BENCH.query_10k' ($(if ($q.p95_ms -le 100 -and $valid.Count -eq 50) { 'PASS' } else { 'FAIL' })) '万条索引 50 次查询 P95≤100 ms（检索层，不含界面）' ("{0} 次，P50 {1:N2} ms，P95 {2:N2} ms" -f $valid.Count, $q.p50_ms, $q.p95_ms) 'search10k.json' '' 'automated' $m
    if ($q.n1000) {
      $raw1 = @($q.n1000.samples_ms); $v1 = @($raw1 | Where-Object { $_ -gt 0 })
      $m1 = [ordered]@{ unit = '次'; planned = 50; received = $raw1.Count; valid = $v1.Count; failed = $raw1.Count - $v1.Count; missing = [math]::Max(0, 50 - $raw1.Count)
        p50_ms = $q.n1000.p50_ms; p95_ms = $q.n1000.p95_ms; source = 'search10k.json:n1000.samples_ms' }
      Add-Case 'BENCH.query_1k' ($(if ($q.n1000.p95_ms -le 100 -and $v1.Count -eq 50) { 'PASS' } else { 'FAIL' })) '千条索引 同一 50 次查询 P95≤100 ms（检索层，不含界面）' ("{0} 次，P50 {1:N2} ms，P95 {2:N2} ms" -f $v1.Count, $q.n1000.p50_ms, $q.n1000.p95_ms) 'search10k.json' '' 'automated' $m1
    }
  }
}

# ---------------------------------------------------------------- 进程组采样（Windows）
function Get-Group([int]$rootPid, [string]$profileDir) {
  # 只收真正的子孙进程：子进程的创建时间必须不早于父进程（Windows 会复用 PID，
  # 早已退出的父进程 PID 可能等于本应用 PID，不加这条会把一大批无关的系统进程算进来）
  $all = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CreationDate, CommandLine)
  $root = $all | Where-Object { $_.ProcessId -eq $rootPid } | Select-Object -First 1
  if (-not $root) { return @() }
  $set = @{ "$($root.ProcessId)" = $root }
  $queue = New-Object System.Collections.Queue
  $queue.Enqueue($root)
  while ($queue.Count) {
    $p = $queue.Dequeue()
    foreach ($c in $all | Where-Object { $_.ParentProcessId -eq $p.ProcessId -and $_.ProcessId -ne $p.ProcessId -and $_.CreationDate -ge $p.CreationDate }) {
      if (-not $set.ContainsKey("$($c.ProcessId)")) { $set["$($c.ProcessId)"] = $c; $queue.Enqueue($c) }
    }
  }
  foreach ($c in $all | Where-Object { $_.Name -like 'msedgewebview2*' -and $_.CommandLine -and $_.CommandLine.Contains($profileDir) }) { $set["$($c.ProcessId)"] = $c }
  return $set.Values
}
function Group-Sample([int]$rootPid, [string]$profileDir) {
  $grp = Get-Group $rootPid $profileDir
  $ids = @($grp | ForEach-Object { [int]$_.ProcessId })
  $ws = (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -ErrorAction SilentlyContinue | Where-Object { $ids -contains [int]$_.IDProcess } | Measure-Object WorkingSetPrivate -Sum).Sum
  $cpu = 0.0
  foreach ($i in $ids) { $p = Get-Process -Id $i -ErrorAction SilentlyContinue; if ($p) { $cpu += $p.TotalProcessorTime.TotalSeconds } }
  return [pscustomobject]@{ t = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds(); ws = [double]$ws; cpu_seconds = $cpu; procs = $ids.Count }
}
function Sample-Group([int]$rootPid, [string]$profileDir, [int]$seconds) {
  $samples = @()
  # 按墙钟 1 Hz 采样：每次采样本身要花几百毫秒，只睡剩余时间，保证 60 秒窗口有约 60 个样本
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  for ($i = 0; $i -le $seconds; $i++) {
    $samples += Group-Sample $rootPid $profileDir
    $wait = ($i + 1) * 1000 - $sw.ElapsedMilliseconds
    if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
  }
  $first = $samples[0]; $last = $samples[-1]
  $win = [math]::Max(1, ($last.t - $first.t) / 1000)
  $cpuPct = 100.0 * ($last.cpu_seconds - $first.cpu_seconds) / $win / [Environment]::ProcessorCount
  return @{ samples = $samples; n = $samples.Count; cpu_pct = [math]::Round($cpuPct, 3); avg_mib = [math]::Round((($samples | Measure-Object ws -Average).Average) / 1MB, 1); peak_mib = [math]::Round((($samples | Measure-Object ws -Maximum).Maximum) / 1MB, 1); max_procs = ($samples | Measure-Object procs -Maximum).Maximum }
}
function Residue([string]$profileDir) {
  return @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($profileDir) }).Count
}
function Find-AppExe {
  foreach ($p in @((Join-Path $Target "release/valmoments-studio$ExeSuffix"), (Join-Path $Desktop "target/release/valmoments-studio$ExeSuffix"))) { if (Test-Path $p) { return $p } }
  return $null
}

# ---------------------------------------------------------------- UI：前端构建 + 交互回归（R1–R4、UI-02）+ 真实窗口冒烟
$E2ERequired = @('R1.wide_duration_and_controls', 'R1.export_range_8_to_18', 'R1.no_page_errors', 'R1.stale_response_ABA', 'R1.load_failure_then_recover', 'R1.autoplay_off',
  'R1.narrow_right_click', 'R8.native_16x9_label', 'R2.cancel_keeps_window', 'R2.esc_keeps_window', 'R2.disk_full_keeps_window', 'R2.unwritable_keeps_window',
  'R2.stale_save_keeps_window', 'R2.save_then_destroy', 'R2.discard_needs_confirm', 'R3.select_B_marks_B', 'R3.slow_resolve_discarded', 'R3.split_uses_selected_media',
  'R4.hidden_library_paused', 'R4.no_playback_on_templates', 'R4.timeline_stops_at_out', 'R4.seam_preview_stops', 'UI-02.delete_targets_highlight_only', 'UI-02.search_delete_edits_text',
  'R7.autosave_error_visible', 'R7.recovery_choices',
  'S1.offline_B_selected_delete', 'S1.changed_B_selected_delete', 'S1.first_offline', 'S1.all_offline', 'S1.slow_A_after_B', 'S1.keyboard_select',
  'S1.undo_then_reselect', 'S1.switch_project_then_delete', 'S1.reconnect_then_delete', 'S2.later_keeps_pending_reenter', 'S9.replace_one_undo', 'T1.restore_confirm_dirty', 'T3.register_and_reconnect', 'T3.null_id_fallback', 'U2.read_only_blocks_writes', 'U3.unverified_blocks_export', 'V1.conflict_blocks_overwrite', 'V3.confirm_token_bound_to_candidate',
  'W1.source_conflict_prompt_and_save_blocked', 'W1.keep_current_keeps_draft', 'W3.not_restored_reported_and_retry', 'W5.mismatch_confirm_uses_token',
  'A.stale_search_keeps_selection_and_player', 'A.request_timeline_merged_by_id', 'B.workbench_matrix_buttons', 'D.resume_state_preserved', 'D.resume_rapid_toggle_workbench_dirty')

function Suite-UI {
  Expect (@('UI.build') + ($E2ERequired | ForEach-Object { "E2E.$_" }))
  if (-not (Has-Tool 'pnpm')) { Block-All (@('UI.build') + ($E2ERequired | ForEach-Object { "E2E.$_" })) '缺少 pnpm/Node'; return }
  $ui = Join-Path $Desktop 'ui'
  $r = Run-Step 'ui.install' 'pnpm' @('install', '--frozen-lockfile') $ui
  $r = Run-Step 'ui.build' 'pnpm' @('run', 'build') $ui
  Add-Case 'UI.build' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '前端发布构建' "exit=$($r.code)" (Split-Path $r.log -Leaf)
  $e2eOut = Join-Path $Out 'e2e'
  $r = Run-Step 'ui.e2e' 'node' @('e2e/run.cjs', $e2eOut) $ui @{ VM_UI_DIST = (Join-Path $ui 'dist') }
  $j = Join-Path $e2eOut 'e2e-results.json'
  if (Test-Path $j) { [void](Import-Cases $j 'E2E.') } else { Add-Case 'E2E.run' 'FAIL' '交互回归产出结果' "exit=$($r.code)" (Split-Path $r.log -Leaf) }
  # 第二轮审核随包的独立复现脚本（原样保留），修复后必须退出 0
  Expect @('E2E.audit_offline_round2')
  $ao = Join-Path $Out 'audit-offline'
  $r = Run-Step 'ui.audit_offline' 'node' @('e2e/audit-offline.cjs', $ao) $ui @{ VM_UI_DIST = (Join-Path $ui 'dist') }
  Add-Case 'E2E.audit_offline_round2' ($(if ($r.code -eq 0) { 'PASS' } elseif ($r.code -eq 2) { 'BLOCKED' } else { 'FAIL' })) '审核复现脚本 audit-offline.cjs：离线/已变更 B 有重连入口且不发 remove(s1)' "exit=$($r.code)" (Split-Path $r.log -Leaf)
  # 第三轮审核随包脚本 independent-r3.cjs（原样保留）：S4.new_path_no_id 是注入空 ID 的异常场景，按设计仍判 false（前端兜底另见 E2E.T3.null_id_fallback）；
  # 另两条必须为 true：库内重连对照、同 ID 有修改时不会不经确认直接恢复
  Expect @('E2E.audit_independent_r3')
  $ir = Join-Path $Out 'independent-r3'
  $r = Run-Step 'ui.independent_r3' 'node' @('e2e/independent-r3.cjs', $ir) $ui @{ VM_UI_DIST = (Join-Path $ui 'dist') }
  $obsF = Join-Path $ir 'observed.json'
  if ($r.code -eq 2 -or -not (Test-Path $obsF)) { Add-Case 'E2E.audit_independent_r3' ($(if ($r.code -eq 2) { 'BLOCKED' } else { 'FAIL' })) '审核脚本 independent-r3.cjs 完整执行' "exit=$($r.code)，无 observed.json" (Split-Path $r.log -Leaf) }
  else {
    $obs = @(Get-Content $obsF -Raw | ConvertFrom-Json)
    $get = { param($id) $obs | Where-Object { $_.id -eq $id } | Select-Object -First 1 }
    $k = & $get 'S4.known_target'; $n = & $get 'S4.new_path_no_id'; $d = & $get 'S2.dirty_same_id_ui_guard'
    $ok = $k -and $k.ok -and $d -and $d.ok -and $n -and (-not $n.ok) -and (-not ($n.commands -contains 'open_clip'))
    Add-Case 'E2E.audit_independent_r3' ($(if ($ok) { 'PASS' } else { 'FAIL' })) 'independent-r3：库内重连对照通过；同 ID 有修改时不经确认不恢复；注入空 ID 时不打开视频（该条按设计为 false）' ("known_target={0} dirty_guard={1} new_path_no_id={2}（open_clip 调用：{3}）" -f $k.ok, $d.ok, $n.ok, ($n.commands -contains 'open_clip')) 'independent-r3/observed.json'
  }
  # 第四轮审核随包脚本 independent-r4.cjs（原样保留）：可写对照、只读禁保存、空 ID 禁导出、离线禁导出四项都必须通过
  Expect @('E2E.audit_independent_r4')
  $i4 = Join-Path $Out 'independent-r4'
  $r = Run-Step 'ui.independent_r4' 'node' @('e2e/independent-r4.cjs', $i4) $ui @{ VM_UI_DIST = (Join-Path $ui 'dist') }
  Add-Case 'E2E.audit_independent_r4' ($(if ($r.code -eq 0) { 'PASS' } elseif ($r.code -eq 2) { 'BLOCKED' } else { 'FAIL' })) 'independent-r4：normal / archive_failed / no_clip_id / offline 四项通过' "exit=$($r.code)" ((Split-Path $r.log -Leaf))
  # 第七轮 B：空素材 ID 新脚本（拒绝播放与导出 → 提示重试 → 补齐合法 ID 后恢复）；第三轮 independent-r3 保留为历史对照
  Expect @('E2E.null_id_recover')
  $ni = Join-Path $Out 'null-id-recover'
  $r = Run-Step 'ui.null_id_recover' 'node' @('e2e/null-id-recover.cjs', $ni) $ui @{ VM_UI_DIST = (Join-Path $ui 'dist') }
  Add-Case 'E2E.null_id_recover' ($(if ($r.code -eq 0) { 'PASS' } elseif ($r.code -eq 2) { 'BLOCKED' } else { 'FAIL' })) 'null-id-recover.cjs：空 ID 拒绝播放/入出点/导出；再次空 ID 提示重试不报成功；补齐后播放与导出恢复' "exit=$($r.code)" 'null-id-recover/null-id-recover.json'
  if ($OnWindows) {
    Expect @('UI.smoke_window', 'UI.exit_no_residue')
    $exe = Find-AppExe
    if (-not $exe) { Block-All @('UI.smoke_window', 'UI.exit_no_residue') '未找到 release 可执行文件（先运行 -Suite Package）' }
    else {
      $prof = Join-Path $Out 'ui-profile 中文'
      New-Item -ItemType Directory -Force -Path $prof | Out-Null
      $env:VM_PROFILE_DIR = $prof; $env:VM_FFMPEG_DIR = $FfDir
      $p = Start-Process -FilePath $exe -PassThru
      Start-Sleep -Seconds 12
      $alive = -not $p.HasExited
      $grp = if ($alive) { @(Get-Group $p.Id $prof) } else { @() }
      Add-Case 'UI.smoke_window' ($(if ($alive -and (Test-Path (Join-Path $prof 'library.sqlite'))) { 'PASS' } else { 'FAIL' })) '窗口启动、独立资料目录建库' "存活=$alive 进程=$($grp.Count)" 'ui-profile'
      if ($alive) { $null = $p.CloseMainWindow(); Start-Sleep -Seconds 6; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
      Start-Sleep -Seconds 10
      $left = Residue $prof
      Add-Case 'UI.exit_no_residue' ($(if ($left -eq 0) { 'PASS' } else { 'FAIL' })) '退出 10 秒后无本应用遗留进程' "遗留 $left"
      Remove-Item Env:VM_PROFILE_DIR -ErrorAction SilentlyContinue
    }
  }
  foreach ($m in 'UI-01', 'UI-03', 'UI-04', 'UI-05', 'UI-06', 'PLAY-02', 'PLAY-03') {
    Add-Case $m 'NOT_RUN' '见 docs/rewrite/manual-checks.md' '需要人工在真实窗口操作' '' '人工项：自动回归只覆盖其中的前端逻辑' 'manual'
  }
}

# ---------------------------------------------------------------- Package：打包、隔离安装、空闲资源、卸载、旧版不受影响
function Snapshot-Dir([string]$d) {
  if (-not (Test-Path $d)) { return 'absent' }
  return (Get-ChildItem -Recurse -File $d -ErrorAction SilentlyContinue | ForEach-Object { "$($_.FullName)|$($_.Length)|$($_.LastWriteTimeUtc.Ticks)" } | Sort-Object) -join "`n"
}
function Suite-Package {
  $req = @('PKG.build', 'PKG.installer_size', 'PKG.install_dir', 'PERF-01.idle_ci', 'PERF-03.exit_residue_ci', 'PKG.uninstall', 'PKG.old_version_untouched')
  Expect $req
  if (-not $OnWindows) { Block-All $req '安装包只在 Windows 上构建与安装'; return }
  $oldDirs = @((Join-Path $env:APPDATA 'ValMomentsManager'), (Join-Path $env:LOCALAPPDATA 'Programs\ValMoments'), (Join-Path $env:LOCALAPPDATA 'ValMomentsManager'))
  $before = $oldDirs | ForEach-Object { Snapshot-Dir $_ }
  if (-not $Installer) {
    if (-not (Has-Tool 'cargo') -or -not (Has-Tool 'pnpm')) { Block-All $req '缺少 cargo 或 pnpm，无法打包'; return }
    $r = Run-Step 'pkg.build' 'pnpm' @('dlx', '@tauri-apps/cli@2', 'build', '--config', 'src-tauri/tauri.conf.json') $Desktop
    Add-Case 'PKG.build' ($(if ($r.code -eq 0) { 'PASS' } else { 'FAIL' })) '锁定依赖构建 release 安装包' "exit=$($r.code)" (Split-Path $r.log -Leaf)
    $Installer = Get-ChildItem -Recurse -Filter '*setup.exe' -Path (Join-Path $Target 'release/bundle') -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
  } else { Add-Case 'PKG.build' 'PASS' '使用指定安装包' $Installer '' '' 'automated' }
  if (-not $Installer -or -not (Test-Path $Installer)) { Add-Case 'PKG.installer_size' 'FAIL' '生成 NSIS 安装包' '未找到'; return }
  $sz = (Get-Item $Installer).Length
  Add-Case 'PKG.installer_size' 'PASS' '压缩安装包大小（单列报告）' ("{0} 字节 = {1:N2} MiB" -f $sz, ($sz / 1MB)) (Split-Path $Installer -Leaf)
  $dir = Join-Path $Out 'install 隔离'
  Start-Process -FilePath $Installer -ArgumentList '/S', "/D=$dir" -Wait | Out-Null
  $exe = Join-Path $dir 'valmoments-studio.exe'
  $bytes = (Get-ChildItem -Recurse -File $dir | Measure-Object -Property Length -Sum).Sum
  $mib = [math]::Round($bytes / 1MB, 2)
  $parts = Get-ChildItem -Recurse -File $dir | Group-Object { if ($_.Directory.Name -eq 'ffmpeg') { 'ffmpeg' } elseif ($_.Extension -eq '.exe') { 'exe' } else { 'other' } } | ForEach-Object { "$($_.Name)=$([math]::Round(($_.Group | Measure-Object Length -Sum).Sum / 1MB, 2))MiB" }
  Add-Case 'PKG.install_dir' ($(if ($mib -le 80 -and (Test-Path $exe)) { 'PASS' } else { 'FAIL' })) '基础安装目录（含随包 ffmpeg/ffprobe）≤80 MiB' "$bytes 字节 = $mib MiB（$($parts -join '，')）；系统 WebView2 另计" 'install'
  $wv = Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' -ErrorAction SilentlyContinue
  Add-Case 'PKG.webview2' ($(if ($wv) { 'PASS' } else { 'NOT_RUN' })) '记录系统 WebView2 版本' ($(if ($wv) { $wv.pv } else { '未检测到' })) '' '' 'record'
  if (Test-Path $exe) {
    $prof = Join-Path $Out 'pkg-profile'
    New-Item -ItemType Directory -Force -Path $prof | Out-Null
    $env:VM_PROFILE_DIR = $prof
    $proc = Start-Process -FilePath $exe -PassThru
    Start-Sleep -Seconds 15
    if (-not $proc.HasExited) {
      Start-Sleep -Seconds $IdleSeconds   # 静置
      $s = Sample-Group $proc.Id $prof $IdleSeconds
      $s | ConvertTo-Json -Depth 5 | Out-File -Encoding utf8 (Join-Path $Out 'perf01-idle.json')
      $ok = ($s.cpu_pct -lt 1) -and ($s.avg_mib -le 300) -and ($s.n -ge $IdleSeconds - 5)
      Add-Case 'PERF-01.idle_ci' ($(if ($ok) { 'PASS' } else { 'FAIL' })) "空库静置 $IdleSeconds 秒后再采 $IdleSeconds 秒：平均 CPU <1%，平均私有工作集 ≤300 MiB（CI 虚拟机参考）" "样本 $($s.n) · CPU $($s.cpu_pct)% · 平均 $($s.avg_mib) MiB · 峰值 $($s.peak_mib) MiB · 最多 $($s.max_procs) 个进程" 'perf01-idle.json' '' 'automated-ci'
      $null = $proc.CloseMainWindow(); Start-Sleep -Seconds 6
      if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
      Start-Sleep -Seconds 10
      $left = Residue $prof
      Add-Case 'PERF-03.exit_residue_ci' ($(if ($left -eq 0) { 'PASS' } else { 'FAIL' })) '退出 10 秒后无遗留进程' "遗留 $left" '' '' 'automated-ci'
    } else {
      Add-Case 'PERF-01.idle_ci' 'FAIL' '安装版能启动' "进程退出码 $($proc.ExitCode)"
      Add-Case 'PERF-03.exit_residue_ci' 'NOT_RUN' '退出残留' '程序未能启动' ''
    }
    Remove-Item Env:VM_PROFILE_DIR -ErrorAction SilentlyContinue
  }
  $un = Get-ChildItem -Path $dir -Filter 'uninstall*.exe' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
  if ($un) { Start-Process -FilePath $un -ArgumentList '/S' -Wait; Start-Sleep -Seconds 3 }
  Add-Case 'PKG.uninstall' ($(if ($un -and -not (Test-Path $exe)) { 'PASS' } else { 'FAIL' })) '静默卸载后程序文件移除（用户数据保留在独立资料目录）' "卸载程序=$([bool]$un) 残留程序=$((Test-Path $exe))"
  $after = $oldDirs | ForEach-Object { Snapshot-Dir $_ }
  $same = (($before -join '##') -eq ($after -join '##'))
  Add-Case 'PKG.old_version_untouched' ($(if ($same) { 'PASS' } else { 'FAIL' })) '安装、运行、卸载前后旧版配置目录与安装目录逐文件不变' ("快照一致=$same（{0}）" -f (($oldDirs | ForEach-Object { if (Test-Path $_) { '存在' } else { '不存在' } }) -join '/'))
}

# ---------------------------------------------------------------- Bench：真实程序 + 校准片，判定交给 vmtest analyze-bench
function Analyze-Bench([string]$play, [string]$mem, [string]$residue) {
  $vt = Join-Path $Target "release/vmtest$ExeSuffix"
  if (-not (Test-Path $vt)) { $vt = Build-Vmtest }
  if (-not $vt) { Block-All @('PLAY-01.diag', 'PERF-02.ci', 'PERF-03.ci') '缺少 vmtest'; return }
  $r = Run-Step 'bench.analyze' $vt @('analyze-bench', $play, $mem, $Out, $residue, [string][Environment]::ProcessorCount)
  if (-not (Import-Cases (Join-Path $Out 'bench-cases.json'))) { Add-Case 'BENCH.analyze' 'FAIL' '判定产出结果' "exit=$($r.code)" (Split-Path $r.log -Leaf) }
}

function Suite-Bench {
  Expect @('PLAY-01.diag', 'PERF-02.ci', 'PERF-03.ci')
  $exe = Find-AppExe
  $vt = Join-Path $Target "release/vmtest$ExeSuffix"
  $miss = @()
  if (-not $OnWindows) { $miss += '非 Windows' }
  if (-not $exe) { $miss += "发布版可执行文件（$Target/release）" }
  if (-not (Test-Path $vt)) { $miss += "vmtest（$vt）" }
  if (-not (Test-Path (Join-Path $FfDir "ffmpeg$ExeSuffix"))) { $miss += '随包 ffmpeg' }
  if ($miss.Count) {
    Block-All @('PLAY-01.diag', 'PERF-02.ci', 'PERF-03.ci') ('缺少：' + ($miss -join '、') + '（先运行 -Suite Package 与 -Suite Media）')
  } else {
    $clips = Join-Path $Out 'bench clips 校准'
    $r = Run-Step 'bench.gen10' $vt @('gen10', $clips) $Desktop @{ VM_FFMPEG_DIR = $FfDir }
    if ($Inject -eq 'zero_videos') { Get-ChildItem $clips -Filter '*.mp4' | Remove-Item -Force }
    $prof = Join-Path $Out 'bench-profile'
    New-Item -ItemType Directory -Force -Path $prof | Out-Null
    $env:VM_PROFILE_DIR = $prof; $env:VM_BENCH_PLAY = $clips; $env:VM_BENCH_ROUNDS = '5'; $env:VM_BENCH_CLIPS = '10'; $env:VM_FFMPEG_DIR = $FfDir; $env:VM_BENCH_PERF02 = '1'
    $p = Start-Process -FilePath $exe -PassThru
    $rep = Join-Path $prof 'bench-play.json'
    $mem = New-Object System.Collections.ArrayList
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    for ($i = 0; $i -lt 2400 -and -not (Test-Path $rep); $i++) {
      if ($p.HasExited) { break }
      [void]$mem.Add((Group-Sample $p.Id $prof))
      $wait = ($i + 1) * 1000 - $sw.ElapsedMilliseconds
      if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
    }
    $memFile = Join-Path $Out 'perf02-memory.json'
    ConvertTo-Json -InputObject @($mem) -Depth 3 | Out-File -Encoding utf8 $memFile
    if (-not $p.HasExited) { Start-Sleep -Seconds 3; if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
    Start-Sleep -Seconds 10
    $left = Residue $prof
    foreach ($k in 'VM_PROFILE_DIR', 'VM_BENCH_PLAY', 'VM_BENCH_ROUNDS', 'VM_BENCH_CLIPS', 'VM_BENCH_PERF02') { Remove-Item "Env:$k" -ErrorAction SilentlyContinue }
    $play = Join-Path $Out 'play01-diag.json'
    if (Test-Path $rep) { Copy-Item $rep $play } else { '{}' | Out-File -Encoding utf8 $play }
    Analyze-Bench $play $memFile ([string]$left)
    Remove-Item -Recurse -Force $clips -ErrorAction SilentlyContinue
  }
  Add-Case 'PLAY-01' 'NOT_RUN' '10 段 1080p60 实片轮转 50 次，以可见正确画面计时 P50≤300ms P95≤750ms' '需要可见窗口与录屏/采样取证' '' '应用内帧回调计时只作诊断（PLAY-01.diag）' 'manual'
  Add-Case 'PLAY-04' 'NOT_RUN' '2 分钟 1080p60 单独播放/扫描/导出时的丢帧与停画' '需要真机' '' '' 'manual'
}

# 判定自检：对已有输入（或合成的合格输入）运行判定；可注入单一缺陷
function Suite-BenchAnalyze {
  Expect @('PLAY-01.diag', 'PERF-02.ci', 'PERF-03.ci')
  $vt = Join-Path $Target "release/vmtest$ExeSuffix"
  if (-not (Test-Path $vt)) { $vt = Build-Vmtest }
  if (-not $vt) { Block-All @('PLAY-01.diag', 'PERF-02.ci', 'PERF-03.ci') '缺少 vmtest'; return }
  $in = $BenchInput
  if (-not $in) {
    $in = Join-Path $Out 'fixture'
    $argv = @('bench-fixture', $in); if ($Inject -and $Inject -ne 'missing_dep' -and $Inject -ne 'fail_assert') { $argv += $Inject }
    $r = Run-Step 'bench.fixture' $vt $argv
  }
  Analyze-Bench (Join-Path $in 'bench-play.json') (Join-Path $in 'perf-samples.json') '0'
}

# ---------------------------------------------------------------- LiveMatch：真机新录像（MATCH-02）与复核（MATCH-03）
function Suite-LiveMatch([bool]$recheck) {
  $ids = if ($recheck) { @('MATCH-03') } else { @('MATCH-02.fields', 'MATCH-02.latency', 'MATCH-02.same_match') }
  if (-not $TestProfile) { foreach ($i in $ids) { Add-Case $i 'BLOCKED' '真机新录像自动关联' '未提供 -TestProfile' '' '需要获准的独立测试资料目录与真实录制' 'live' }; return }
  if ($OnWindows -and (Get-Process -Name 'ValMoments' -ErrorAction SilentlyContinue)) { foreach ($i in $ids) { Add-Case $i 'BLOCKED' '旧版已退出' '旧版仍在运行（不会结束它）' '' '请先手动退出旧版' 'live' }; return }
  $vt = Join-Path $Target "release/vmtest$ExeSuffix"
  if (-not (Test-Path $vt)) { $vt = Build-Vmtest }
  if (-not $vt) { foreach ($i in $ids) { Add-Case $i 'BLOCKED' '取证工具' '缺少 vmtest' '' '' 'live' }; return }
  if ($recheck) {
    Write-Host 'MATCH-03：确认已在新版界面收藏第一段并把手动几杀设为 0，然后已完成：重启新版、按 F5 重复同步、临时改名 WonderfulDb 目录再改回。' -ForegroundColor Cyan
    $r = Run-Step 'livematch.recheck' $vt @('livematch-recheck', $TestProfile, $Out)
    [void](Import-Cases (Join-Path $Out 'livematch-recheck-cases.json'))
  } else {
    Write-Host "MATCH-02：请先用 VM_PROFILE_DIR=`"$TestProfile`" 启动新版（不要导入旧库或清单），保持运行；然后正常打一局。工具最长等待 $LiveMinutes 分钟。" -ForegroundColor Cyan
    $r = Run-Step 'livematch.watch' $vt @('livematch-watch', $TestProfile, $Out, [string]$LiveMinutes)
    [void](Import-Cases (Join-Path $Out 'livematch-cases.json'))
    Write-Host "结果与三时点：$(Join-Path $Out 'livematch.json')；接着按 docs/rewrite/manual-checks.md 做 MATCH-03，并用 -Suite LiveMatchRecheck 复核（结果目录相同）。"
  }
}

# ---------------------------------------------------------------- GateSelfTest：失败注入，证明放行门能拦住
function Suite-GateSelfTest {
  $self = Join-Path $PSScriptRoot 'verify.ps1'
  $pw = (Get-Process -Id $PID).Path
  function Child([string[]]$argv, [hashtable]$envs = @{}) {
    $old = @{}; foreach ($k in $envs.Keys) { $old[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $envs[$k]) }
    $before = @(Get-ChildItem (Join-Path $Desktop 'artifacts/verify') -Directory -ErrorAction SilentlyContinue).Count
    $log = Join-Path $Out ("child-" + (($argv -join '_') -replace '[^\w\-]', '_') + "-" + ($envs.Values -join '_') + ".log")
    & $pw -NoProfile -File $self @argv *>&1 | ForEach-Object { "$_" } | Out-File -Encoding utf8 $log
    $code = $LASTEXITCODE
    foreach ($k in $envs.Keys) { [Environment]::SetEnvironmentVariable($k, $old[$k]) }
    $after = @(Get-ChildItem (Join-Path $Desktop 'artifacts/verify') -Directory -ErrorAction SilentlyContinue).Count
    return @{ code = $code; newRuns = $after - $before; log = (Split-Path $log -Leaf) }
  }
  $checks = @(
    @{ id = 'GATE.unknown_suite'; argv = @('-Group', 'Preflite'); env = @{}; want = 'nonzero_no_run'; desc = '拼错的 -Group 值在执行前报错，不运行 All' },
    @{ id = 'GATE.unknown_param'; argv = @('-Suit', 'Core'); env = @{}; want = 'nonzero_no_run'; desc = '未知参数在执行前报错' },
    @{ id = 'GATE.group_alias'; argv = @('-Group', 'BenchAnalyze'); env = @{}; want = 0; desc = '-Group 与 -Suite 等价；合格输入判定通过（退出 0）' }
  )
  foreach ($k in 'zero_videos', 'missing_sample', 'missing_cancel', 'missing_switch', 'missing_mem_window', 'wrong_frame',
    'one_clip_50', 'duplicate_fill', 'negative_ms', 'duplicate_cancel', 'missing_ws', 'missing_peak_window', 'short_dense_window',
    'switch_missing_ms', 'switch_string_ms', 'switch_zero_ms', 'switch_negative_ms', 'switch_huge_ms', 'switch_wrong_frame_ok',
    'switch_dup_seq', 'switch_seq_out_of_range', 'play_missing_ms', 'play_string_ms', 'play_zero_ms',
    'play_frame_8', 'play_clip_swapped', 'switch_opened_wrong', 'switch_mapping_shift', 'switch_missing_opened', 'switch_missing_clip_id',
    'reuse_recovery_window', 'truncate_peak_half', 'dense_duplicate_times', 'duplicate_mark',
    # 第七轮 W6：合法场景清单 / 双端共用向量（docs/rewrite/tools/bench-vectors.json）
    'w6_switch_one_clip_300', 'w6_switch_order_swap', 'w6_switch_frame_8', 'w6_switch_frame_missing', 'w6_play_first_frame_8',
    'w6_play_target_frame_8', 'w6_play_order_swap', 'w6_cancels_all_round1', 'w6_recovery_round2_512mib') {
    $checks += @{ id = "GATE.inject_$k"; argv = @('-Suite', 'BenchAnalyze'); env = @{ VM_VERIFY_INJECT = $k }; want = 1; desc = "注入 $k 后判定失败（退出 1）" }
  }
  $checks += @{ id = 'GATE.inject_missing_dep'; argv = @('-Suite', 'Core'); env = @{ VM_VERIFY_INJECT = 'missing_dep' }; want = 2; desc = '缺少 cargo 时完整生成 BLOCKED 结果并退出 2（脚本自身不报错）' }
  $checks += @{ id = 'GATE.inject_fail_assert'; argv = @('-Suite', 'Core'); env = @{ VM_VERIFY_INJECT = 'fail_assert' }; want = 1; desc = '注入一条失败断言后退出 1' }
  foreach ($c in $checks) {
    if (-not (Has-Tool 'cargo') -and $c.id -eq 'GATE.inject_fail_assert') { Add-Case $c.id 'BLOCKED' $c.desc '缺少 cargo' '' '' 'environment'; continue }
    $r = Child $c.argv $c.env
    $ok = if ($c.want -eq 'nonzero_no_run') { $r.code -ne 0 -and $r.newRuns -eq 0 } else { $r.code -eq $c.want -and $r.newRuns -eq 1 }
    Add-Case $c.id ($(if ($ok) { 'PASS' } else { 'FAIL' })) $c.desc "退出码 $($r.code)，新生成结果目录 $($r.newRuns) 个" $r.log
  }
  # 第七轮：同 ID 合并规则自测（case-merge.selftest.ps1，纯逻辑，不起 cargo）
  $mlog = Join-Path $Out 'case-merge-selftest.log'
  & $pw -NoProfile -File (Join-Path $PSScriptRoot 'case-merge.selftest.ps1') *>&1 | ForEach-Object { "$_" } | Out-File -Encoding utf8 $mlog
  $mcode = $LASTEXITCODE
  Add-Case 'GATE.case_merge_selftest' ($(if ($mcode -eq 0) { 'PASS' } else { 'FAIL' })) '同一用例 ID 多次结果合并：PASS 覆盖 NOT_RUN，FAIL 优先，BLOCKED 保留，只有 NOT_RUN 不算过' "退出码 $mcode" (Split-Path $mlog -Leaf)
  # missing_dep 的结果必须完整、无脚本异常
  $last = Get-ChildItem (Join-Path $Desktop 'artifacts/verify') -Directory | Where-Object { $_.Name -like '*-core-*' } | Sort-Object LastWriteTime | Select-Object -Last 2
  $md = $last | ForEach-Object { Get-Content (Join-Path $_.FullName 'summary.json') -Raw | ConvertFrom-Json } | Where-Object { $_.inject -eq 'missing_dep' } | Select-Object -First 1
  $okMd = $md -and $md.automated_status -eq 'BLOCKED' -and -not (@($md.cases) | Where-Object { $_.id -like 'SCRIPT.*' })
  Add-Case 'GATE.missing_dep_summary_complete' ($(if ($okMd) { 'PASS' } else { 'FAIL' })) '缺依赖时 summary.json 完整、结论 BLOCKED、无脚本异常' ($(if ($md) { "$($md.automated_status)，用例 $(@($md.cases).Count) 条" } else { '没有找到该次结果' }))
}

# ---------------------------------------------------------------- 调度
$exit = 0
try {
  switch ($Suite) {
    'Preflight' { Suite-Preflight }
    'Core' { Suite-Preflight; Suite-Core }
    'Media' { Suite-Preflight; Suite-Media }
    'UI' { Suite-Preflight; Suite-UI }
    'Package' { Suite-Preflight; Suite-Package }
    'All' { Suite-Preflight; Suite-Core; Suite-Media; Suite-Package; Suite-UI }
    'LiveMatch' { Suite-LiveMatch $false }
    'LiveMatchRecheck' { Suite-LiveMatch $true }
    'Bench' { Suite-Preflight; Suite-Bench }
    'BenchAnalyze' { Suite-BenchAnalyze }
    'GateSelfTest' { Suite-GateSelfTest }
  }
} catch {
  Add-Case "SCRIPT.$Suite" 'FAIL' '脚本完整执行' ("脚本异常：" + $_.Exception.Message + " @ " + $_.InvocationInfo.PositionMessage) '' '' 'automated'
}
# 必测项缺失 → NOT_RUN（不得因为没跑就当通过）
foreach ($id in $Expected) { if (-not ($Cases | Where-Object { $_.id -eq $id })) { Add-Case $id 'NOT_RUN' '本套件必测项' '没有产生结果' '' '必测项缺失' 'automated' } }
$auto = @($Cases | Where-Object { $_.kind -in @('automated', 'automated-ci', 'environment', 'diagnostic') })
$fail = @($auto | Where-Object { $_.status -eq 'FAIL' }).Count
$block = @($auto | Where-Object { $_.status -in @('BLOCKED', 'NOT_RUN') -and (($_.kind -eq 'environment' -and $_.status -eq 'BLOCKED') -or $Expected.Contains($_.id)) }).Count
if ($fail -gt 0) { $exit = 1 } elseif ($block -gt 0) { $exit = 2 }
$buildCases = @($Cases | Where-Object { $_.id -in @('PKG.build', 'UI.build', 'VMTEST.build') })
$commit = $null; $dirty = $null
try { $commit = (git -C $Repo rev-parse HEAD 2>$null); $dirty = [bool](git -C $Repo status --porcelain 2>$null) } catch {}
if (-not $commit -and $env:GITHUB_SHA) { $commit = $env:GITHUB_SHA }
$envInfo = [ordered]@{ os = [Environment]::OSVersion.VersionString; logical_processors = [Environment]::ProcessorCount; rustc = (Tool-Version 'rustc'); node = (Tool-Version 'node'); ffmpeg = (Tool-Version (Join-Path $FfDir "ffmpeg$ExeSuffix") '-version') }
if ($OnWindows) {
  try { $envInfo.cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name; $envInfo.gpu = ((Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }) -join '; ') } catch {}
}
$summary = [ordered]@{
  run_id = $RunId; commit = $commit; dirty = $dirty; suite = $Suite; inject = $Inject; ci_run = $env:GITHUB_RUN_ID
  synthetic = [bool]($Suite -in @('BenchAnalyze', 'GateSelfTest') -and -not $BenchInput)
  started = $Started.ToString('o'); seconds = [int]((Get-Date) - $Started).TotalSeconds
  environment = $envInfo
  build_status = $(if (@($buildCases | Where-Object { $_.status -eq 'FAIL' }).Count) { 'FAIL' } elseif ($buildCases.Count) { 'PASS' } else { 'NOT_APPLICABLE' })
  automated_status = $(if ($fail) { 'FAIL' } elseif ($block) { 'BLOCKED' } else { 'PASS' })
  release_status = 'HOLD'
  exit_code = $exit
  expected = @($Expected)
  counts = [ordered]@{ pass = @($Cases | Where-Object { $_.status -eq 'PASS' }).Count; fail = $fail; blocked_or_not_run = $block
    manual_not_run = @($Cases | Where-Object { $_.kind -in @('manual', 'live') -and $_.status -ne 'PASS' }).Count }
  cases = $Cases
}
$summary | ConvertTo-Json -Depth 6 | Out-File -Encoding utf8 (Join-Path $Out 'summary.json')
# 只保留日志与结果：删掉测试资料里的 WebView2 缓存、测试库和视频（体积大，且不是证据）
Get-ChildItem -Path $Out -Recurse -Directory -Filter 'webview' -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
Get-ChildItem -Path $Out -Recurse -File -Include 'library.sqlite*', '*.mp4' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
Write-Host "结果：$Out  exit=$exit（PASS $($summary.counts.pass) / FAIL $fail / 必测缺失或阻塞 $block / 人工未做 $($summary.counts.manual_not_run)）"
exit $exit
