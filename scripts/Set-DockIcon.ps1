# Windows PowerShell 5.1. Reads the pinned apps, never writes config.json.
[CmdletBinding(DefaultParameterSetName='List')]
param(
    [Parameter(ParameterSetName='List')][switch]$List,
    [Parameter(ParameterSetName='Edit',Mandatory=$true)]
    [Parameter(ParameterSetName='Reset',Mandatory=$true)]
    [ValidateNotNullOrEmpty()][string]$Target,
    [Parameter(ParameterSetName='Edit')][string]$Image,
    [Parameter(ParameterSetName='Edit')][switch]$Native,
    [Parameter(ParameterSetName='Edit')][ValidateScript({$_ -eq 0 -or ($_ -ge 50 -and $_ -le 100)})][int]$Size,
    [Parameter(ParameterSetName='Reset',Mandatory=$true)][switch]$Reset,
    [string]$DataRoot = (Join-Path $env:APPDATA 'MacDock-Preview-V2')
)
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -ne 'Desktop') {
    throw 'Please use Windows PowerShell 5.1 (powershell.exe) or run IconTool.exe.'
}
if (-not ('MacDockTools.IconRules' -as [type])) {
    $source = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'IconRules.cs'))
    Add-Type -TypeDefinition $source -ReferencedAssemblies System.dll,System.Core.dll,System.Drawing.dll,System.Web.Extensions.dll
}
$rules = New-Object MacDockTools.IconRules -ArgumentList $DataRoot
if ($PSCmdlet.ParameterSetName -eq 'List') {
    $rules.Targets()
    return
}
if ($Reset) {
    $rules.Reset($Target)
} else {
    if ($Native -and $Image) { throw 'Use either -Native or -Image.' }
    $prior = $rules.Find($Target)
    if (-not $PSBoundParameters.ContainsKey('Size')) {
        if (-not ($Native -or $Image)) { throw 'Choose -Image, -Native, -Size or -Reset.' }
        if ($prior) { $Size = $prior.Size }
    }
    if ($Image) {
        $Image = (Resolve-Path -LiteralPath $Image).ProviderPath
    } elseif (-not $Native -and $prior) {
        $Image = $rules.ImagePath($prior)
        if ($prior.Image -and -not $Image) { throw 'PNG missing. Choose -Image or -Native.' }
    }
    $rules.Save($Target, $Image, $Size)
}
'Settings saved. Quit and reopen MacDock to apply.'
