# Read-only local triage. Does not execute the target, upload a file or change policies.
param([Parameter(Mandatory)][string]$Folder,[ValidateRange(1,30)][int]$Days=7)
$ErrorActionPreference='Stop'
$os=Get-CimInstance Win32_OperatingSystem
$state=try {(Get-MpComputerStatus).SmartAppControlState} catch {'Unavailable'}
$files=foreach($name in 'macdock.exe','IconTool.exe','scripts\Build-IconTool.ps1','scripts\Set-DockIcon.ps1'){
    $p=Join-Path $Folder $name
    if(!(Test-Path -LiteralPath $p -PathType Leaf)){[pscustomobject]@{File=$name;Status='Missing'};continue}
    $sig=Get-AuthenticodeSignature -LiteralPath $p
    [pscustomobject]@{File=$name;SHA256=(Get-FileHash -LiteralPath $p).Hash;Status=$sig.Status.ToString()
        Type=$sig.SignatureType.ToString();Timestamp=[bool]$sig.TimeStamperCertificate}
}
$logState='Read'
$events=try {
    Get-WinEvent -FilterHashtable @{LogName='Microsoft-Windows-CodeIntegrity/Operational';Id=3076,3077,3089;StartTime=(Get-Date).AddDays(-$Days)} |
        ForEach-Object {
            $event=$_
            $x=[xml]$event.ToXml()
            $file=($x.Event.EventData.Data | Where-Object {$_.Name -eq 'FileName'} | Select-Object -First 1).'#text'
            if ($file -and [IO.Path]::GetFileName($file) -match '^(macdock\.exe|icontool\.exe|macdock-update-.*\.ps1|set-dockicon\.ps1|build-icontool\.ps1)$') {
                [pscustomobject]@{TimeUTC=$event.TimeCreated.ToUniversalTime().ToString('o');Id=$event.Id
                    File=[IO.Path]::GetFileName($file);Activity=$x.Event.System.Correlation.ActivityID}
            }
        }
} catch {
    $logState=if($_.FullyQualifiedErrorId -like 'NoMatchingEventsFound*'){'No events in window'}else{'Unavailable'}
}
[pscustomobject]@{WindowsBuild=$os.BuildNumber;SAC=$state;Days=$Days;CodeIntegrityLog=$logState;Events=@($events | Where-Object {$_});Files=$files} | ConvertTo-Json -Depth 4
