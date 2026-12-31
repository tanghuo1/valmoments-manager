param([string[]]$Files)
$bad=0
foreach($f in $Files){ $t=$null;$e=$null
 [void][System.Management.Automation.Language.Parser]::ParseFile($f,[ref]$t,[ref]$e)
 Write-Output ("{0}: {1} error(s)" -f $f,$e.Count)
 foreach($x in $e){ Write-Output ("  L{0}:{1} {2} {3}" -f $x.Extent.StartLineNumber,$x.Extent.StartColumnNumber,$x.ErrorId,$x.Message); $bad++ } }
exit [int]($bad -ne 0)
