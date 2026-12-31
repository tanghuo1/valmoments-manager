# 用 CI 52897180659 的原始 Core 日志回放 verify.ps1 的 Add-Case + Parse-CargoTests，确认同 ID 合并（review6_cross_volume_db_rollback：ignored → ok ⇒ 1 条 PASS）。<CI产物> 换成本地下载目录后运行：pwsh -NoProfile -File merge-e2e.ps1（在仓库根目录）
$src = Get-Content 'desktop/scripts/verify.ps1' -Raw
$ast = [System.Management.Automation.Language.Parser]::ParseInput($src, [ref]$null, [ref]$null)
$PSScriptRoot2='desktop/scripts'
. 'desktop/scripts/case-merge.ps1'
$Cases = New-Object System.Collections.ArrayList
foreach ($n in 'Add-Case','Parse-CargoTests') { $f = $ast.FindAll({ param($a) $a -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $a.Name -eq $n }, $true) | Select-Object -First 1; Invoke-Expression $f.Extent.Text }
[void](Parse-CargoTests '<CI产物>/studio-windows/artifacts/verify/20261231-035525-core-3df1c9/core.test.log'); [void](Parse-CargoTests '<CI产物>/studio-windows/artifacts/verify/20261231-035525-core-3df1c9/core.cross_volume.log')
$x = @($Cases | Where-Object { $_.id -like '*review6_cross_volume_db_rollback' })
"条数=$($x.Count) 状态=$($x[0].status) actual=$($x[0].actual) 总=$($Cases.Count) 重复ID=$(($Cases | Group-Object { $_.id } | Where-Object Count -gt 1).Count)"
