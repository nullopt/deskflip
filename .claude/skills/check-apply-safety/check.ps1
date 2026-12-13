# Runs the exhaustive check of layout switching (tests\apply_exhaustive.rs) and compares what it
# finds with the findings already known and listed in known-findings.txt beside this file.
#
#   check.ps1            run and compare
#   check.ps1 -Stories   also print the step-by-step story of each broken promise
#
# Exit code 0: the check found exactly the known findings (or none, when none are known).
# Exit code 1: something is NEW, CHANGED or FIXED, or the check did not run. Read SKILL.md.

param([switch]$Stories)

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$KnownFile = Join-Path $PSScriptRoot 'known-findings.txt'

Push-Location $Repo
try { $output = @(cargo test --test apply_exhaustive -- --show-output) } finally { Pop-Location }
$cargoExit = $LASTEXITCODE

$scopes = @($output | Where-Object { $_ -match '^SCOPE \| ' })
$found = @($output | Where-Object { $_ -match '^BROKEN \| ' } | Sort-Object -Unique)
$known = @(Get-Content $KnownFile | Where-Object { $_ -match '^BROKEN \| ' } | Sort-Object -Unique)

if ($scopes.Count -ne 2) {
    $output | Select-Object -Last 40
    'RESULT: the check did not run to the end (it did not compile, or a test crashed). Nothing is verified.'
    exit 1
}

# A finding is a promise plus what was made to go wrong. Its run count is part of it: the
# search is the same every time, so a different count means the code behaves differently.
function Get-Key([string]$line) { ($line -split ' \| ')[1..3] -join ' | ' }

$scopes
''
$new = @(); $changed = @()
foreach ($line in $found) {
    if ($known -contains $line) { "KNOWN    $line"; continue }
    $sameFinding = @($known | Where-Object { (Get-Key $_) -eq (Get-Key $line) })
    if ($sameFinding.Count -gt 0) { $changed += $line; "CHANGED  $line   (was: $($sameFinding[0]))" }
    else { $new += $line; "NEW      $line" }
}
$fixed = @($known | Where-Object { $k = Get-Key $_; -not ($found | Where-Object { (Get-Key $_) -eq $k }) })
foreach ($line in $fixed) { "FIXED    $line" }

if ($Stories) {
    ''
    $output | Where-Object { $_ -notmatch '^(SCOPE|BROKEN) \| ' }
}

''
if ($new.Count -eq 0 -and $changed.Count -eq 0 -and $fixed.Count -eq 0) {
    if ($found.Count -eq 0) { 'RESULT: every promise holds in every case checked.' }
    else { "RESULT: no change. The $($found.Count) known findings are still there; nothing new is broken." }
    exit 0
}
"RESULT: $($new.Count) new, $($changed.Count) changed, $($fixed.Count) fixed. Run with -Stories and read SKILL.md, 'Reading the result'."
if ($cargoExit -eq 0 -and $known.Count -gt 0) { 'The check now passes: remove the fixed lines from known-findings.txt.' }
exit 1
