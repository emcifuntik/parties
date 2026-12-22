#!/usr/bin/env pwsh
<#
.SYNOPSIS
  Checks the hard limits of .claude/rules/clean-code.md: 150 characters a line, 600 lines a file.
.DESCRIPTION
  Covers the source files of the Rust workspace and its scripts. The C++ tree, which goes with the cutover, and
  generated bindings are left out, and so are the rows of a table in a doc comment: a row cannot be broken.

  Files that were over a limit when the limits came are listed in scripts/limits-baseline.txt with what they had.
  Such a file may shrink and may not grow.
.PARAMETER Path
  Check these files only. Without it every file git knows of or would add is checked.
.PARAMETER Tighten
  Write the baseline anew where files shrank or left. It never raises a number and never adds a file.
#>
param([string[]]$Path, [switch]$Tighten)
$ErrorActionPreference = 'Stop'

$MaxColumns = 150
$MaxLines = 600
$Covered = '^(crates|apps|fuzz|scripts|packaging|sounds|\.claude|\.github)/.*\.(rs|wgsl|hlsl|ps1|sh|py|js|ts)$'
$Generated = '^crates/(parties-(nvcodec|amf)/src/sys/|parties-proto/src/generated/)'
$TableRow = '^\s*//[/!] \|'

$start = if ($Path) { Split-Path -Parent (Resolve-Path -LiteralPath $Path[0]).Path } else { $PSScriptRoot }
$root = (git -C $start rev-parse --show-toplevel).Replace('\', '/')
$baselineFile = "$root/scripts/limits-baseline.txt"

function Read-Baseline {
  $known = @{}
  if (Test-Path -LiteralPath $baselineFile) {
    foreach ($line in [IO.File]::ReadAllLines($baselineFile)) {
      if ($line -match '^(\d+) (\d+) (.+)$') { $known[$Matches[3]] = @([int]$Matches[1], [int]$Matches[2]) }
    }
  }
  return $known
}

function Measure-Source([string]$File) {
  $lines = [IO.File]::ReadAllLines("$root/$File")
  $long = @()
  for ($at = 0; $at -lt $lines.Length; $at++) {
    if ($lines[$at].Length -gt $MaxColumns -and $lines[$at] -notmatch $TableRow) { $long += $at + 1 }
  }
  return @{ Lines = $lines.Length; Long = $long }
}

if ($Path) {
  $files = $Path | ForEach-Object { (Resolve-Path -LiteralPath $_).Path.Replace('\', '/') } |
    Where-Object { $_.StartsWith("$root/", [StringComparison]::OrdinalIgnoreCase) } |
    ForEach-Object { $_.Substring($root.Length + 1) }
} else {
  $files = git -C $root ls-files --cached --others --exclude-standard
}
$files = @($files | Where-Object { $_ -match $Covered -and $_ -notmatch $Generated -and (Test-Path -LiteralPath "$root/$_") })

$known = Read-Baseline
$kept = @{}
$found = @()
foreach ($file in $files) {
  $size = Measure-Source $file
  $allowed = if ($known.ContainsKey($file)) { $known[$file] } else { @(0, 0) }
  $mostLines = [Math]::Max($MaxLines, $allowed[0])
  if ($size.Lines -gt $mostLines) {
    $why = if ($allowed[0]) { "it had $($allowed[0]) and may not grow" } else { "at most $MaxLines" }
    $found += "${file}: $($size.Lines) lines, $why"
  }
  if ($size.Long.Count -gt $allowed[1]) {
    $found += "${file}:$($size.Long[0]): $($size.Long.Count) lines over $MaxColumns characters, $($allowed[1]) allowed"
  }
  $lines = if ($size.Lines -gt $MaxLines) { [Math]::Min($size.Lines, $allowed[0]) } else { 0 }
  $long = [Math]::Min($size.Long.Count, $allowed[1])
  if ($lines -or $long) { $kept[$file] = "$lines $long $file" }
}

if ($Tighten -and -not $Path) {
  $head = '# lines over-long-lines file: what was over the limits when they came. Written by check-limits.ps1 -Tighten.'
  $rows = @($kept.Keys | Sort-Object | ForEach-Object { $kept[$_] })
  [IO.File]::WriteAllText($baselineFile, (@($head) + $rows -join "`n") + "`n")
}

$found
if ($found.Count) { exit 1 }
Write-Output "limits: $($files.Count) files, all within $MaxColumns characters and $MaxLines lines or no worse than before"
exit 0
