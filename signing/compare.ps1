# Defense in depth in CI. Authenticode and timestamp validation are still mandatory.
function CompareSignedProgram($Before,$After) {
    $a=[IO.File]::ReadAllBytes($Before)
    $b=[IO.File]::ReadAllBytes($After)
    $pe=[BitConverter]::ToInt32($a,60)
    if ([BitConverter]::ToUInt32($a,$pe) -ne 0x4550) {throw 'Expected PE'}
    $optional=$pe+24
    if ([BitConverter]::ToUInt16($a,$optional) -ne 0x20b) {throw 'Expected PE32+'}
    $security=$optional+112+4*8
    if ([BitConverter]::ToUInt64($a,$security) -ne 0) {throw 'Input was already signed'}
    $offset=[BitConverter]::ToUInt32($b,$security)
    $length=[BitConverter]::ToUInt32($b,$security+4)
    if ($offset -lt $a.Length -or $offset -gt $a.Length+7 -or $offset%8 -or
        $length -lt 8 -or $offset+$length -ne $b.Length) {throw 'Unexpected certificate table'}
    # Only the checksum, security directory and appended certificate/padding may change.
    [Array]::Copy($a,$optional+64,$b,$optional+64,4)
    [Array]::Copy($a,$security,$b,$security,8)
    [Array]::Resize[byte]([ref]$a,[int]$offset)
    [Array]::Resize[byte]([ref]$b,[int]$offset)
    if (![Linq.Enumerable]::SequenceEqual[byte]($a,$b)) {throw 'Signed program differs from build input'}
}
