# Included in the signed updater only. The local developer build has no production key.
function AssertPublisher([string]$Path) {
    $s = Microsoft.PowerShell.Security\Get-AuthenticodeSignature -LiteralPath $Path
    if ($s.Status -ne 'Valid' -or $s.SignatureType -ne 'Authenticode' -or
        !$s.SignerCertificate -or !$s.TimeStamperCertificate) { throw 'Trusted timestamped signature required' }
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        $id = [BitConverter]::ToString($hash.ComputeHash($s.SignerCertificate.RawData)).Replace('-','')
    } finally { $hash.Dispose() }
    if ($id -ne $script:PublisherSHA256) { throw 'Unapproved signing certificate' }
}
function AssertBundle([string]$Directory) {
    foreach ($file in 'macdock.exe','IconTool.exe','scripts\Set-DockIcon.ps1','scripts\Build-IconTool.ps1') {
        AssertPublisher ([IO.Path]::Combine($Directory,$file))
    }
}
