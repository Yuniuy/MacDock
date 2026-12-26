# Offline checks. Never sign, run a downloaded program, change trust or publish.
param([Parameter(Mandatory)][string]$Work)
$ErrorActionPreference='Stop'
$work=[IO.Path]::GetFullPath($Work)
function Reject([string]$name,[scriptblock]$test,[string]$reason) {
    try {& $test} catch {
        if ($_.Exception.Message -notmatch $reason) {throw}
        "PASS $name"; return
    }
    throw "Unexpected acceptance: $name"
}
. "$PSScriptRoot/../src/update/trust.ps1"
. "$PSScriptRoot/compare.ps1"
Reject 'Missing production pin' {& "$PSScriptRoot/pipeline.ps1" Prepare -Work $work -Certificate ''} 'Configure the approved'
$script:PublisherSHA256='1'*64
Reject 'Unsigned helper' {AssertPublisher "$work/scripts-in/MacDock.Update.ps1"} 'Trusted timestamped'
Reject 'Unsigned package' {AssertBundle "$work/inspection"} 'Trusted timestamped'
Reject 'Unsigned PE as signed output' {CompareSignedProgram "$work/programs-in/macdock.exe" "$work/inspection/macdock.exe"} 'certificate table'
$trusted=(Get-Command pwsh.exe).Source
$s=Get-AuthenticodeSignature -LiteralPath $trusted
if ($s.Status -ne 'Valid' -or $s.SignatureType -ne 'Authenticode' -or !$s.TimeStamperCertificate) {
    throw 'Need a timestamped Microsoft-signed pwsh.exe for this verification test'
}
Reject 'Unapproved certificate' {AssertPublisher $trusted} 'Unapproved signing'
$script:PublisherSHA256=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s.SignerCertificate.RawData))
AssertPublisher $trusted
'PASS known trusted timestamped local PowerShell signature (test fixture only)'
$bad=Join-Path $work 'corruption-test.bin.exe'
if (Test-Path $bad) {throw 'Choose fresh test directory'}
try {
    $data=[IO.File]::ReadAllBytes($trusted)
    $data[64]=$data[64] -bxor 1
    [IO.File]::WriteAllBytes($bad,$data)
    Reject 'Corrupted signed fixture' {AssertPublisher $bad} 'Trusted timestamped'
} finally {if (Test-Path -LiteralPath $bad) {Remove-Item -LiteralPath $bad}}
