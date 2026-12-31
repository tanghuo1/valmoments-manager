param([string[]]$Files)
$bad = 0
foreach ($f in $Files) { $t = $null; $e = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($f, [ref]$t, [ref]$e); Write-Host ("{0}: {1} 个解析错误" -f (Split-Path $f -Leaf), $e.Count); foreach ($x in $e) { Write-Host "  $($x.Extent.StartLineNumber): $($x.Message)" }; $bad += $e.Count }
exit $bad
