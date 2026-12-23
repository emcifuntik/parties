#!/usr/bin/env pwsh
<#
.SYNOPSIS
  PostToolUse hook: checks the file Claude just edited against the clean code limits.
.DESCRIPTION
  Reads the hook payload from stdin, takes the edited file path and runs scripts/check-limits.ps1 on it.
  Exit 0: nothing to report. Exit 2: the violations on stderr are fed back to Claude.
  Files outside this repository and non-source files are ignored. A broken payload never blocks work.
#>
$ErrorActionPreference = 'Stop'

function Read-HookPayload {
  try {
    return [Console]::In.ReadToEnd() | ConvertFrom-Json
  } catch {
    return $null
  }
}

function Get-EditedFile($Payload) {
  if (-not $Payload) { return $null }
  $candidate = $Payload.tool_input.file_path
  if (-not $candidate) { $candidate = $Payload.tool_response.filePath }
  if (-not $candidate) { return $null }
  if (-not (Test-Path -LiteralPath $candidate -PathType Leaf)) { return $null }
  return (Resolve-Path -LiteralPath $candidate).Path
}

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$editedFile = Get-EditedFile (Read-HookPayload)
if (-not $editedFile) { exit 0 }

$insideRepo = $editedFile.StartsWith($repoRoot + [System.IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)
if (-not $insideRepo) { exit 0 }

$report = & (Join-Path $repoRoot 'scripts/check-limits.ps1') -Path $editedFile
if ($LASTEXITCODE -eq 0) { exit 0 }

$message = @(
  'Clean code limits violated in the file you just edited (.claude/rules/clean-code.md):'
  $report
  'Fix this before moving on. Over 600 lines: split the file by responsibility. Over 150 characters: name an'
  'intermediate value or extract a function. Do not suppress the check or change the limits.'
) -join [System.Environment]::NewLine
[Console]::Error.WriteLine($message)
exit 2
