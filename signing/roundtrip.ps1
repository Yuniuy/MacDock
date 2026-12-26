# A private test folder only. Never start the extracted files.
param([string]$Zip,[string]$SHA,[string]$Version,[string]$Source,[string]$Destination)
$ErrorActionPreference='Stop'
if (Test-Path -LiteralPath $Destination) { throw 'Expected an empty workspace' }
# v49.7 and this checkout use the same package reader. Protect the fixture against drift.
$reader=Join-Path $PSScriptRoot '../src/update/package.ps1'
$code=[IO.File]::ReadAllText($reader)
$null=git rev-parse --verify v49.7:src/update/package.ps1
if ($LASTEXITCODE -ne 0) {throw 'Fetch the v49.7 tag for compatibility tests'}
$legacyOid=git rev-parse v49.7:src/update/package.ps1
$actual=git hash-object --path=src/update/package.ps1 $reader
if (!$legacyOid -or $actual -ne $legacyOid) {throw 'Legacy package reader changed; test both revisions explicitly'}
. ([scriptblock]::Create($code))
$name="MacDock-V$Version-Windows-x64.zip"
$bytes=[IO.File]::ReadAllBytes($Zip)
$asset=@{name=$name;size=$bytes.Length;digest="sha256:$SHA";browser_download_url="https://github.com/Yuniuy/MacDock/releases/download/v$Version/$name"}
$pkg=SelectPackage @{tag_name="v$Version";draft=$false;prerelease=$false;assets=@($asset)} 'v49.7'
if (!$pkg) {throw 'Legacy version selection failed'}
$files=@(StageZip $bytes $pkg $Destination)
if ($files.Count -ne 16 -or $files[-1] -cne 'macdock.exe') {throw 'Unexpected installation order'}
foreach ($file in $files) {
    if ((Get-FileHash -LiteralPath "$Source/$file").Hash -ne (Get-FileHash -LiteralPath "$Destination/$file").Hash) {throw "Byte mismatch for $file"}
}
$bytes[0]=$bytes[0] -bxor 1
$rejected=$false
try {CheckHash $bytes $pkg} catch {$rejected=$true}
if (!$rejected) {throw 'Tampered package was accepted'}
'PASS legacy v49.7 selection, SHA-256, exact 16 files, unchanged extracted bytes, corruption rejection'
