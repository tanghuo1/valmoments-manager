# case-merge.ps1 的自测：同一用例 ID 在全量里 ignored（NOT_RUN）、在 --ignored 单跑里出结果时的合并规则。
# 用法：pwsh -NoProfile -File desktop/scripts/case-merge.selftest.ps1   （全部通过退出 0，否则退出 1）
# verify.ps1 -Suite GateSelfTest 会以 GATE.case_merge_selftest 运行本脚本。
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'case-merge.ps1')

$script:pass = 0; $script:fail = 0
function Check([string]$name, [bool]$cond, [string]$detail = '') {
  if ($cond) { $script:pass++; Write-Host "[PASS] $name" } else { $script:fail++; Write-Host "[FAIL] $name $detail" }
}
function C([string]$id, [string]$status, [string]$actual, [string]$kind = 'automated', [string]$ev = '') {
  return [ordered]@{ id = $id; status = $status; expected = 'x'; actual = $actual; evidence = $ev; reason = ''; kind = $kind }
}
# 复刻 verify.ps1 末尾的阻塞计数，确认合并后不再把已单跑通过的 ignored 用例算作「必测缺失/阻塞」
function BlockCount($cases, $expected) {
  @($cases | Where-Object { $_.status -in @('BLOCKED', 'NOT_RUN') -and (($_.kind -eq 'environment' -and $_.status -eq 'BLOCKED') -or $expected -contains $_.id) }).Count
}

$xv = 'TEST.vm-library.workspace::tests::review6_cross_volume_db_rollback'

# 1. CI 52897180659 的原样场景：全量 ignored → 单跑 ok ⇒ 一条 PASS，阻塞计数 0
$L = New-Object System.Collections.ArrayList
[void](Add-MergedCase $L (C $xv 'NOT_RUN' 'ignored' 'automated' 'core.test.log'))
[void](Add-MergedCase $L (C $xv 'PASS' 'ok' 'automated' 'core.cross_volume.log'))
Check 'ignored→ok 只留一条' ($L.Count -eq 1) "条数=$($L.Count)"
Check 'ignored→ok 记 PASS' ($L[0].status -eq 'PASS') $L[0].status
Check 'ignored→ok 证据取单跑日志' ($L[0].evidence -eq 'core.cross_volume.log') $L[0].evidence
Check 'ignored→ok actual 保留两次原始结果' ($L[0].actual -eq 'ignored → ok') $L[0].actual
Check 'ignored→ok merged_from=NOT_RUN,PASS' ((@($L[0].merged_from) -join ',') -eq 'NOT_RUN,PASS') (@($L[0].merged_from) -join ',')
Check 'ignored→ok 阻塞计数 0' ((BlockCount $L @($xv)) -eq 0)

# 2. 全量 ignored → 单跑 FAILED ⇒ FAIL（不得被吞）
$L = New-Object System.Collections.ArrayList
[void](Add-MergedCase $L (C $xv 'NOT_RUN' 'ignored'))
[void](Add-MergedCase $L (C $xv 'FAIL' 'FAILED'))
Check 'ignored→FAILED 记 FAIL' ($L.Count -eq 1 -and $L[0].status -eq 'FAIL') $L[0].status

# 3. FAIL 优先于一切：先 FAIL 后 PASS、先 FAIL 后 BLOCKED、先 PASS 后 FAIL
foreach ($pair in @(@('FAIL', 'PASS'), @('FAIL', 'BLOCKED'), @('FAIL', 'NOT_RUN'), @('PASS', 'FAIL'), @('BLOCKED', 'FAIL'))) {
  $L = New-Object System.Collections.ArrayList
  [void](Add-MergedCase $L (C 'TEST.x.a' $pair[0] $pair[0]))
  [void](Add-MergedCase $L (C 'TEST.x.a' $pair[1] $pair[1]))
  Check "$($pair[0])→$($pair[1]) 记 FAIL" ($L.Count -eq 1 -and $L[0].status -eq 'FAIL') $L[0].status
}

# 4. 单跑因环境被阻塞：全量 ignored → BLOCKED(environment) ⇒ BLOCKED，阻塞计数仍为 1
$L = New-Object System.Collections.ArrayList
[void](Add-MergedCase $L (C $xv 'NOT_RUN' 'ignored'))
[void](Add-MergedCase $L (C $xv 'BLOCKED' '同盘' 'environment'))
Check 'ignored→BLOCKED 记 BLOCKED' ($L.Count -eq 1 -and $L[0].status -eq 'BLOCKED') $L[0].status
Check 'ignored→BLOCKED kind 取 environment' ($L[0].kind -eq 'environment') $L[0].kind
Check 'ignored→BLOCKED 阻塞计数 1（未执行不算过）' ((BlockCount $L @()) -eq 1)
# BLOCKED 不被 PASS 覆盖
$L = New-Object System.Collections.ArrayList
[void](Add-MergedCase $L (C 'TEST.x.b' 'BLOCKED' 'b' 'environment'))
[void](Add-MergedCase $L (C 'TEST.x.b' 'PASS' 'ok'))
Check 'BLOCKED→PASS 仍记 BLOCKED' ($L[0].status -eq 'BLOCKED') $L[0].status

# 5. 只有 NOT_RUN（Linux 上无人单跑）⇒ 仍 NOT_RUN，必测时计入阻塞
$L = New-Object System.Collections.ArrayList
[void](Add-MergedCase $L (C $xv 'NOT_RUN' 'ignored'))
Check '只有 ignored 仍 NOT_RUN' ($L[0].status -eq 'NOT_RUN')
Check '只有 ignored 且必测 ⇒ 阻塞计数 1' ((BlockCount $L @($xv)) -eq 1)
[void](Add-MergedCase $L (C $xv 'NOT_RUN' 'ignored'))
Check '两次 ignored 仍一条 NOT_RUN' ($L.Count -eq 1 -and $L[0].status -eq 'NOT_RUN')

# 6. 不同 ID 互不影响；三次出现时按最严重的结果
$L = New-Object System.Collections.ArrayList
[void](Add-MergedCase $L (C 'TEST.x.c' 'PASS' 'ok'))
[void](Add-MergedCase $L (C 'TEST.x.d' 'NOT_RUN' 'ignored'))
Check '不同 ID 各一条' ($L.Count -eq 2 -and $L[0].status -eq 'PASS' -and $L[1].status -eq 'NOT_RUN')
[void](Add-MergedCase $L (C 'TEST.x.d' 'PASS' 'ok'))
[void](Add-MergedCase $L (C 'TEST.x.d' 'FAIL' 'FAILED'))
Check '三次出现 NOT_RUN→PASS→FAIL 记 FAIL' ($L.Count -eq 2 -and $L[1].status -eq 'FAIL' -and (@($L[1].merged_from) -join ',') -eq 'NOT_RUN,PASS,FAIL') ((@($L[1].merged_from) -join ','))

# 7. 未知状态必须报错（不静默当通过）
$threw = $false; try { [void](Merge-CaseStatus 'PASS' 'OK') } catch { $threw = $true }
Check '未知状态报错' $threw

Write-Host "case-merge 自测：PASS $script:pass / FAIL $script:fail"
if ($script:fail -gt 0 -or $script:pass -eq 0) { exit 1 } else { exit 0 }
