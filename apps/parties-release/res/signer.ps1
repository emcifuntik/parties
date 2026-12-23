# Prints the name in the certificate that signed the executable
# $env:PARTIES_SIGNED. It fails unless Windows finds the signature valid, and
# unless it has a time stamp: without one it ends with the certificate.
#
# This is the one place that asks: `parties-release` has it built in
# (src/windows/signature.rs), and .github/scripts/sign-windows.ps1 runs it.
# The path comes as a variable: it is data, not a part of a script.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$signature = Get-AuthenticodeSignature -LiteralPath $env:PARTIES_SIGNED
if ($signature.Status -ne 'Valid') { throw ('no valid signature: ' + $signature.Status) }
if (-not $signature.TimeStamperCertificate) { throw 'a signature without a time stamp' }
$signature.SignerCertificate.GetNameInfo('SimpleName', $false)
