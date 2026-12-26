# Run with PowerShell 7 from the repository root. Never publish from this script.
param(
    [Parameter(Mandatory)][ValidateSet('Prepare','Scripts','Programs','Package','Inspect','Local')][string]$Step,
    [string]$Work='target/signing',
    [string]$Certificate=$env:MACDOCK_CERT_SHA256
)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
Set-Location $root
$work=[IO.Path]::GetFullPath($Work)
$versionLine=Select-String -Path 'src/update.rs' -Pattern '^pub const VERSION: &str = "v(\d+\.\d+(?:\.\d+)?)";'
if (!$versionLine) {throw 'Missing public version'}
$v=$versionLine.Matches[0].Groups[1].Value
$v4=($v.Split('.')+@('0','0'))[0..3] -join '.'
$zipName="MacDock-V$v-Windows-x64.zip"
$utf8=[Text.UTF8Encoding]::new($true)
function TextFile($path,$value) {
    [IO.File]::WriteAllText($path,($value -replace '\r?\n',"`r`n"),$utf8)
}
function NewFolder($name) {
    $dir=Join-Path $work $name
    if (Test-Path -LiteralPath $dir) {throw "Refusing to reuse $dir"}
    [void][IO.Directory]::CreateDirectory($dir)
    $dir
}
function StrictSet($dir,$names) {
    $files=@(Get-ChildItem -LiteralPath $dir -Recurse -File -Force)
    if ($files.Count -ne $names.Count) {throw "Unexpected number of files under $dir"}
    foreach ($f in $files) {
        if ($f.Length -eq 0 -or [IO.Path]::GetRelativePath($dir,$f.FullName).Replace('\','/') -cnotin $names) {
            throw "Unexpected file $f"
        }
    }
}
function Metadata($dir) {
    foreach ($name in $programs) {
        $m=[Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $dir $name))
        if ($m.ProductName -cne 'MacDock' -or $m.ProductVersion -cne $v4 -or $m.FileVersion -cne $v4) {
            throw "Invalid version resource for $name. Expected MacDock $v4"
        }
    }
}
$programs=@('macdock.exe','IconTool.exe')
$scripts=@('MacDock.Update.ps1','Set-DockIcon.ps1','Build-IconTool.ps1')
$static=@('LICENSE','fonts/Inter-OFL.txt','fonts/Inter.ttf','fonts/PlateDisplay.ttf','fonts/PlateText.ttf',
    'fonts/SourceHanSans-OFL.txt','fonts/SourceHanSansCN-Regular.otf','scripts/IconRules.cs','scripts/IconTool.cs')
$local=$Step -in 'Local','Inspect'
if (!$local) {
    if ($Certificate -notmatch '^[a-fA-F0-9]{64}$' -or $Certificate -match '^0+$') {throw 'Configure the approved production leaf SHA-256 first'}
    $script:PublisherSHA256=$Certificate
    . "$root/src/update/trust.ps1"
}
if ($Step -eq 'Prepare') {
    $dir=NewFolder 'scripts-in'
    $helper='$script:RequirePublisher=$true' + "`n" + '$script:PublisherSHA256=' + "'$Certificate'" + "`n"
    foreach ($part in 'trust','package','window','run') {
        $helper+=[IO.File]::ReadAllText("$root/src/update/$part.ps1")+"`n"
    }
    TextFile "$dir/MacDock.Update.ps1" $helper
    foreach ($name in $scripts[1..2]) {
        $source=[IO.File]::ReadAllText("$root/scripts/$name")
        # Pin any sibling C# inputs before a trusted script can compile them.
        $guard=foreach ($cs in 'IconRules.cs','IconTool.cs') {
            $sha=(Get-FileHash "scripts/$cs").Hash
            "if ((Get-FileHash -LiteralPath (Join-Path `$PSScriptRoot '$cs')).Hash -ne '$sha') {throw 'Changed $cs'}"
        }
        $tokens=$null;$errors=$null
        $ast=[Management.Automation.Language.Parser]::ParseInput($source,[ref]$tokens,[ref]$errors)
        if ($errors -or !$ast.ParamBlock) {throw "Cannot prepare $name"}
        TextFile "$dir/$name" ($source.Insert($ast.ParamBlock.Extent.EndOffset,"`n"+($guard -join "`n")+"`n"))
    }
    StrictSet $dir $scripts
    foreach ($file in Get-ChildItem $dir) {
        $tokens=$null;$errors=$null
        [void][Management.Automation.Language.Parser]::ParseFile($file.FullName,[ref]$tokens,[ref]$errors)
        if ($errors) {throw $errors[0]}
    }
    if ($env:GITHUB_OUTPUT) {Add-Content $env:GITHUB_OUTPUT "version=$v4"}
    return
}
if ($Step -in 'Scripts','Package') {
    StrictSet "$work/scripts-out" $scripts
    foreach ($name in $scripts) {
        $signed="$work/scripts-out/$name"
        AssertPublisher $signed
        $original=[IO.File]::ReadAllBytes("$work/scripts-in/$name")
        $bytes=[IO.File]::ReadAllBytes($signed)
        if ($bytes.Length -le $original.Length -or ![Linq.Enumerable]::SequenceEqual[byte]($original,[byte[]]$bytes[0..($original.Length-1)])) {throw "Changed script $name"}
    }
    if ($Step -eq 'Scripts') {return}
}
if ($Step -eq 'Programs') {
    StrictSet "$work/programs-in" $programs
    Metadata "$work/programs-in"
    return
}
if ($Step -eq 'Inspect') {
    $dir="$work/inspection"
    Metadata $dir
    foreach ($name in $programs + @('scripts/Build-IconTool.ps1','scripts/Set-DockIcon.ps1')) {
        $f=Join-Path $dir $name
        [pscustomobject]@{Name=$name;Status=(Get-AuthenticodeSignature $f).Status.ToString();SHA256=(Get-FileHash $f).Hash}
    }
    return
}
$bin=if ($local) {"$work/programs-in"} else {"$work/programs-out"}
StrictSet $bin $programs
Metadata $bin
$stage=NewFolder 'stage'
foreach ($file in $static) {
    $dst=Join-Path $stage $file
    [void][IO.Directory]::CreateDirectory((Split-Path $dst))
    Copy-Item -LiteralPath "$root/$file" -Destination $dst
}
foreach ($file in $programs) {Copy-Item -LiteralPath "$bin/$file" -Destination $stage}
foreach ($file in $scripts[1..2]) {
    $src=if ($local) {"$root/scripts/$file"} else {"$work/scripts-out/$file"}
    Copy-Item -LiteralPath $src -Destination "$stage/scripts"
}
foreach ($pair in @(@('en','Quick Start - English.txt'),@('zh-CN','先读我 - 使用说明.txt'))) {
    $guide=[IO.File]::ReadAllText("$root/docs/quick-start.$($pair[0]).txt")
    if (!$guide.Contains("V$v")) {throw 'Quick start version mismatch'}
    TextFile "$stage/$($pair[1])" $guide
}
Copy-Item -LiteralPath "$root/docs/release-v$v.md" -Destination "$stage/Release Notes.md"
if (!$local) {
    AssertBundle $stage
    . "$PSScriptRoot/compare.ps1"
    foreach ($name in $programs) {
        CompareSignedProgram "$work/programs-in/$name" "$stage/$name"
    }
    $embedded=[IO.File]::ReadAllBytes("$work/scripts-out/MacDock.Update.ps1")
    # Check the exact signed resource is present, even if an old build directory was supplied.
    $exe=[Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes("$stage/macdock.exe"))
    if (!$exe.Contains([Text.Encoding]::Latin1.GetString($embedded))) {throw 'Missing signed updater'}
}
$dest=if ($local) {NewFolder 'local-only'} else {NewFolder 'verified'}
$zip=Join-Path $dest $zipName
if ($local) {$zip=Join-Path $dest "MacDock-V$v-UNSIGNED-LOCAL.zip"}
# Explicit forward slashes and no directory entries: v49.7 rejects anything else.
$a=[IO.Compression.ZipFile]::Open($zip,'Create')
try {
    foreach ($file in Get-ChildItem -LiteralPath $stage -Recurse -File) {
        $rel=[IO.Path]::GetRelativePath($stage,$file.FullName).Replace('\','/')
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($a,$file.FullName,$rel)
    }
} finally {$a.Dispose()}
$sha=(Get-FileHash $zip).Hash.ToLowerInvariant()
# Test with the actual legacy updater using Windows PowerShell 5.1 (WPF).
& powershell.exe -NoProfile -NonInteractive -File "$root/signing/roundtrip.ps1" $zip $sha $v $stage "$work/inspection"
if ($LASTEXITCODE -ne 0) {throw 'Updater validation failed'}
if (!$local) {AssertBundle "$work/inspection"}
if ((Get-FileHash $zip).Hash -ne $sha) {throw 'ZIP changed after inspection'}
Set-Content -Encoding ascii -LiteralPath "$dest/SHA256SUMS.txt" -Value "$sha  $([IO.Path]::GetFileName($zip))"
