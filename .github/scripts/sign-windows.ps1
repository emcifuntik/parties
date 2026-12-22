#!/usr/bin/env pwsh
<#
.SYNOPSIS
  Has the signing service sign every .exe of a folder, and puts what came back and is signed into another one.
.DESCRIPTION
  The service is the one the releases of 1.x are signed with (release.yml): it takes an executable over HTTPS and
  returns it signed. HOME_CODE_SIGN_URL, HOME_CODE_SIGN_TOKEN, HOME_CF_ACCESS_CLIENT_ID and
  HOME_CF_ACCESS_CLIENT_SECRET say where it is and who asks. An address without a scheme is one of https. The
  request is made with the curl of Git for Windows, as the releases of 1.x make it.

  A file is in the folder -To only when Windows finds its signature valid, with a time stamp and in the name of
  -Publisher. The folder must not be there before. Neither a secret nor the address of the service is printed: of a
  failed request it says the number curl ended with or the status of the answer, and nothing curl says.
.PARAMETER Tries
  How often one file is sent when the service does not answer, or not with an executable signed that way. An answer
  that refuses the request is not asked for again.
.PARAMETER TimeLimit
  How many seconds one try may take, with the way there and back.
.PARAMETER Pause
  How many seconds lie between two tries.
#>
param(
  [Parameter(Mandatory)][string]$From,
  [Parameter(Mandatory)][string]$To,
  [Parameter(Mandatory)][string]$Publisher,
  [int]$Tries = 4,
  [int]$TimeLimit = 300,
  [int]$Pause = 15
)
$ErrorActionPreference = 'Stop'
$signer = Join-Path $PSScriptRoot '../../apps/parties-release/res/signer.ps1'

$secrets = 'HOME_CODE_SIGN_URL', 'HOME_CODE_SIGN_TOKEN', 'HOME_CF_ACCESS_CLIENT_ID', 'HOME_CF_ACCESS_CLIENT_SECRET'
foreach ($name in $secrets) {
  if (-not [Environment]::GetEnvironmentVariable($name)) { throw "The secret $name is not set" }
}
$address = $env:HOME_CODE_SIGN_URL
if ($address -notmatch '^[a-z][a-z0-9+.-]*://') { $address = "https://$address" }
# The token goes over TLS only. The stand-in of test_sign_windows.py is on this machine.
if ($address -notmatch '^(https://|http://127\.0\.0\.1:)') { throw 'HOME_CODE_SIGN_URL is not https' }

# The one of the system is another build, with another choice of what it speaks.
$curl = Join-Path (git --exec-path) '../../bin/curl.exe'
if (-not (Test-Path -LiteralPath $curl)) { throw 'There is no curl of Git for Windows' }

# A value of a configuration file of curl.
function ConvertTo-CurlValue([string]$Text) { '"' + $Text.Replace('\', '\\').Replace('"', '\"') + '"' }

# Sends $File once, and says what is wrong with the answer in $Answer; nothing when it is signed. `Final` is an
# answer that another try does not change.
function Send-Once([string]$File, [string]$Answer) {
  Remove-Item -LiteralPath $Answer -Force -ErrorAction Ignore
  # On the standard input: the arguments of a program are there for every other one to read.
  $request = @(
    "url = $(ConvertTo-CurlValue $address)"
    'request = "POST"'
    "header = $(ConvertTo-CurlValue "X-Sign-Token: $env:HOME_CODE_SIGN_TOKEN")"
    "header = $(ConvertTo-CurlValue "CF-Access-Client-Id: $env:HOME_CF_ACCESS_CLIENT_ID")"
    "header = $(ConvertTo-CurlValue "CF-Access-Client-Secret: $env:HOME_CF_ACCESS_CLIENT_SECRET")"
    "data-binary = $(ConvertTo-CurlValue "@$File")"
    "output = $(ConvertTo-CurlValue $Answer)"
    'write-out = "%{http_code}"'
    "max-time = $TimeLimit"
  )
  $status = $request | & $curl --disable --silent --config - 2>$null
  if ($LASTEXITCODE) { return @{ Problem = "no answer, curl ended with $LASTEXITCODE" } }
  if ($status -ne '200') {
    # A redirect as well: the service has one address, and a page to sign in is on another.
    return @{ Problem = "status $status"; Final = $status -match '^[34]' -and $status -notin '408', '429' }
  }
  if (-not (Test-Path -LiteralPath $Answer) -or -not (Get-Item -LiteralPath $Answer).Length) {
    return @{ Problem = 'an empty answer' }
  }
  $env:PARTIES_SIGNED = $Answer
  try { $name = & $signer } catch { return @{ Problem = "$_" } }
  if ($name -cne $Publisher.Trim()) { return @{ Problem = 'signed in another name than the publisher'; Final = $true } }
}

$files = @(Get-ChildItem -LiteralPath $From -Filter '*.exe' -File)
if (-not $files) { throw "There is no .exe in $From" }
$To = (New-Item -ItemType Directory -Path $To).FullName
# On the same volume, so that a file gets its place in one step.
$work = (New-Item -ItemType Directory -Path "$To.part" -Force).FullName
try {
  foreach ($file in $files) {
    $answer = Join-Path $work $file.Name
    for ($try = 1; $wrong = Send-Once $file.FullName $answer; $try++) {
      if ($wrong.Final -or $try -ge $Tries) { throw "$($file.Name) is not signed: $($wrong.Problem)" }
      Write-Host "$($file.Name): $($wrong.Problem). Once more in $Pause s"
      Start-Sleep -Seconds $Pause
    }
    Move-Item -LiteralPath $answer -Destination (Join-Path $To $file.Name)
    Write-Host "$($file.Name) is signed by the publisher, with a time stamp"
  }
} finally {
  Remove-Item -LiteralPath $work -Recurse -Force
}
