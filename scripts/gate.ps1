#!/usr/bin/env pwsh
<#
.SYNOPSIS
  The quality gate of a change: limits, formatting and lints of the packages it touches.
.DESCRIPTION
  Tests are not part of it. The full suite runs on GitHub after a push; here only the tests a change adds or
  changes are run, and only when they are named with -Test.
.PARAMETER Package
  The packages to check. Without it: those with changes since -Since.
.PARAMETER Since
  The commit the change starts from (default HEAD: what is not committed yet).
.PARAMETER Test
  Arguments of `cargo test`, one string per run: -Test '-p parties-ui --lib live::route::video'
.EXAMPLE
  pwsh scripts/gate.ps1 -Test '-p parties-store --test settings'
#>
param([string[]]$Package, [string]$Since = 'HEAD', [string[]]$Test)
$ErrorActionPreference = 'Stop'

$root = git -C $PSScriptRoot rev-parse --show-toplevel
Set-Location -LiteralPath $root
if (-not $Package) {
  $changed = @(git diff --name-only $Since) + @(git ls-files --others --exclude-standard)
  $Package = @($changed | Where-Object { $_ -match '^(crates|apps)/([^/]+)/' } | ForEach-Object { ($_ -split '/')[1] } | Sort-Object -Unique)
}
$summary = @()

function Invoke-Step([string]$Name, [scriptblock]$Body) {
  Write-Host "== $Name"
  $clock = [Diagnostics.Stopwatch]::StartNew()
  & $Body | Out-Host
  $word = if ($LASTEXITCODE -eq 0) { 'ok' } else { 'FAILED' }
  $script:summary += '{0,-7} {1} ({2:n0} s)' -f $word, $Name, $clock.Elapsed.TotalSeconds
}

Invoke-Step 'limits' { & "$root/scripts/check-limits.ps1" }
if ($Package) {
  $names = $Package -join ', '
  Invoke-Step "fmt: $names" {
    $bad = 0
    foreach ($name in $Package) {
      $manifest = @("crates/$name/Cargo.toml", "apps/$name/Cargo.toml") | Where-Object { Test-Path $_ }
      cargo fmt --check --manifest-path $manifest
      if ($LASTEXITCODE) { $bad = 1 }
    }
    $global:LASTEXITCODE = $bad
  }
  $chosen = @($Package | ForEach-Object { '-p', $_ })
  Invoke-Step "clippy: $names" { cargo clippy --locked --all-targets @chosen -- -D warnings }
} else {
  $summary += 'skipped fmt, clippy: no package changed'
}
foreach ($run in $Test) {
  $arguments = $run -split '\s+'
  Invoke-Step "test $run" {
    cargo test --locked @arguments | Tee-Object -Variable said
    # A name that fits no test would pass otherwise.
    if ($LASTEXITCODE -eq 0 -and -not ($said -match '^test result: ok\. [1-9]')) {
      Write-Host 'no test ran: check the name'
      $global:LASTEXITCODE = 1
    }
  }
}
if (-not $Test) { $summary += 'not run tests: none named; GitHub runs them all after the push' }

Write-Host "`nGATE"
$summary | ForEach-Object { Write-Host "  $_" }
if ($summary -match '^FAILED') { exit 1 }
