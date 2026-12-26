# This code is embedded in macdock.exe. Never execute script text from a release.
$ErrorActionPreference='Stop'
Add-Type -AssemblyName PresentationFramework,PresentationCore,WindowsBase,System.IO.Compression,System.Net.Http
function L($english,$chinese) { if ($env:MD_ZH -eq '1') { $chinese } else { $english } }
function VersionOf([string]$tag) {
    if ($tag -cnotmatch '\Av[0-9]{1,5}\.[0-9]{1,5}(\.[0-9]{1,5})?\z') { throw 'Invalid tag' }
    [version]($tag.Substring(1) + $(if (!$Matches[1]) {'.0'}))
}
function SelectPackage($release,$current) {
    $tag=$release.tag_name
    if ($release.draft -ne $false -or $release.prerelease -ne $false) {throw 'Not stable'}
    $next=VersionOf $tag
    $from=VersionOf $current
    # v49.8.x is the bridge. A user may miss v1.0.0 while offline.
    if ($from.Major -eq 49 -and $from.Minor -eq 8 -and $next.Major -eq 1) {
        if ($tag -cnotmatch '\Av1\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\z') {return}
    } elseif ($next -le $from -or ($from.Major -lt 49 -and $next.Major -eq 49)) {return}
    $name='MacDock-V'+$tag.Substring(1)+'-Windows-x64.zip'
    $url='https://github.com/Yuniuy/MacDock/releases/download/'+$tag+'/'+$name
    $files=@($release.assets | Where-Object {$_.name -ceq $name})
    if ($files.Count -ne 1) {throw 'No unique x64 package'}
    $asset=$files[0]
    if ($asset.browser_download_url -cne $url -or $asset.digest -cnotmatch '\Asha256:[a-f0-9]{64}\z' -or
        [long]$asset.size -lt 1 -or [long]$asset.size -gt 64MB) {throw 'Invalid package metadata'}
    @{tag=$tag;url=$url;size=[long]$asset.size;hash=$asset.digest.Substring(7)}
}
function CheckHash($bytes,$pkg) {
    $sha=[Security.Cryptography.SHA256]::Create()
    try {
        $actual=[BitConverter]::ToString($sha.ComputeHash([byte[]]$bytes)).Replace('-','')
        if ($actual -ne $pkg.hash -or $bytes.Length -ne $pkg.size) {throw 'SHA-256'}
    } finally {$sha.Dispose()}
}
function StageZip($bytes,$pkg,$stage) {
    CheckHash $bytes $pkg
    $allowed=@('macdock.exe','IconTool.exe','先读我 - 使用说明.txt','Quick Start - English.txt','Release Notes.md','LICENSE',
        'scripts/Build-IconTool.ps1','scripts/Set-DockIcon.ps1','scripts/IconTool.cs','scripts/IconRules.cs',
        'fonts/Inter-OFL.txt','fonts/Inter.ttf','fonts/PlateDisplay.ttf','fonts/PlateText.ttf','fonts/SourceHanSans-OFL.txt','fonts/SourceHanSansCN-Regular.otf')
    $archive=[IO.Compression.ZipArchive]::new([IO.MemoryStream]::new([byte[]]$bytes),[IO.Compression.ZipArchiveMode]::Read)
    try {
        $total=0L
        $files=@()
        foreach ($entry in $archive.Entries) {
            $name=$entry.FullName
            $total+=$entry.Length
            if ($name -cnotin $allowed -or $name -in $files -or $entry.Length -le 0 -or $total -gt 160MB) {throw 'Unexpected archive layout'}
            $path=[IO.Path]::Combine($stage,$name)
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
            $inputFile=$entry.Open()
            try {
                $outputFile=[IO.File]::Open($path,'CreateNew','Write')
                try {
                    $buffer=[byte[]]::new(65536)
                    while (($n=$inputFile.Read($buffer,0,$buffer.Length)) -gt 0) {
                        if ($outputFile.Position+$n -gt $entry.Length) {throw 'Size limit'}
                        $outputFile.Write($buffer,0,$n)
                    }
                    if ($outputFile.Length -ne $entry.Length) {throw 'Truncated entry'}
                } finally {$outputFile.Dispose()}
            } finally {$inputFile.Dispose()}
            $files+=$name
        }
        if ($files.Count -ne $allowed.Count) {throw 'Incomplete archive'}
        # Swap the program last, after its dependencies.
        @($files | Where-Object {$_ -ne 'macdock.exe'}) + 'macdock.exe'
    } finally {$archive.Dispose()}
}
function CheckFolder($root) {
    foreach ($name in @('.','fonts','scripts')) {
        $p=[IO.Path]::Combine($root,$name)
        if (![IO.Directory]::Exists($p) -or ([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint)) {throw 'Invalid installation directory'}
    }
}
function ReplaceFiles($root,$stage,$files,[scriptblock]$launch) {
    CheckFolder $root
    $done=[Collections.Stack]::new()
    try {
        foreach ($name in $files) {
            $src=[IO.Path]::Combine($stage,$name)
            $dst=[IO.Path]::Combine($root,$name)
            $bak=$src+'.previous'
            if ([IO.File]::Exists($dst)) {
                if ([IO.File]::GetAttributes($dst) -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked file'}
                [IO.File]::Replace($src,$dst,$bak)
            } else { [IO.File]::Move($src,$dst) }
            $done.Push(@{dst=$dst;bak=$bak})
        }
        & $launch
    } catch {
        $failed=$false
        foreach ($f in $done) {
            try {
                if ([IO.File]::Exists($f.bak)) { [IO.File]::Copy($f.bak,$f.dst,$true) }
                else { [IO.File]::Delete($f.dst) }
            } catch {$failed=$true}
        }
        if ($failed) {throw 'RESTORE'}
        throw
    }
}
