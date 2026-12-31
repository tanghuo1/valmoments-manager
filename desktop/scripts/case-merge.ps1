# 同一用例 ID 多次出现时的合并规则（verify.ps1 与 case-merge.selftest.ps1 共用；第七轮 CI 52897180659 修复）
#
# 背景：默认 #[ignore] 的测试在全量 cargo test 里记为 ignored → NOT_RUN，随后又用 --ignored 单独跑一次，
# 同一个 TEST.* ID 会出现两条。旧逻辑不去重，summary 里同时有 NOT_RUN 和 PASS，NOT_RUN 那条被算进「必测缺失/阻塞」。
#
# 规则（严重度从高到低）：FAIL > BLOCKED > PASS > NOT_RUN
#   - FAIL 优先于一切：任何一次失败都保留为 FAIL，不会被另一次 PASS 覆盖。
#   - 单跑因环境被阻塞（BLOCKED）时仍记 BLOCKED，不会因全量里那条 NOT_RUN 或别处的 PASS 变成通过。
#   - PASS 覆盖 NOT_RUN（全量里 ignored、单跑通过）。
#   - 只有 NOT_RUN 的仍是 NOT_RUN：没跑就不算过。
# 合并后只留一条，actual 写明各次原始结果（例如 "ignored → ok"），merged_from 列出各次状态，便于审计。

$script:CaseRank = @{ NOT_RUN = 0; PASS = 1; BLOCKED = 2; FAIL = 3 }

function Merge-CaseStatus([string]$a, [string]$b) {
  if (-not $script:CaseRank.ContainsKey($a)) { throw "未知状态：$a" }
  if (-not $script:CaseRank.ContainsKey($b)) { throw "未知状态：$b" }
  if ($script:CaseRank[$b] -gt $script:CaseRank[$a]) { return $b } else { return $a }
}

# 把新用例 $c0（有序字典）并入列表 $list：ID 未出现过则追加；出现过则按上面的规则合并为一条。返回合并后的那条。
function Add-MergedCase([System.Collections.ArrayList]$list, $c0) {
  $prev = $null
  foreach ($x in $list) { if ($x.id -eq $c0.id) { $prev = $x; break } }
  if ($null -eq $prev) { [void]$list.Add($c0); return $c0 }
  # 注意：if 表达式会把单元素数组展开成字符串，再 += 就成了字符串拼接；这里显式用列表
  $from = New-Object System.Collections.Generic.List[string]
  if ($prev.Contains('merged_from')) { foreach ($s in $prev['merged_from']) { $from.Add([string]$s) } } else { $from.Add([string]$prev.status) }
  $from.Add([string]$c0.status)
  $win = Merge-CaseStatus $prev.status $c0.status
  $actual = "$($prev.actual) → $($c0.actual)"
  if ($win -ne $prev.status) {
    # 新结果更严重（或 PASS 覆盖 NOT_RUN）：证据、原因、类型取新的那次
    foreach ($k in @('expected', 'evidence', 'reason', 'kind')) { $prev[$k] = $c0[$k] }
    if ($c0.Contains('metrics')) { $prev['metrics'] = $c0['metrics'] }
    $prev.status = $win
  }
  $prev.actual = $actual
  $prev['merged_from'] = $from.ToArray()
  return $prev
}
