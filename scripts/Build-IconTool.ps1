# Rebuild the optional desktop tool using the Windows .NET Framework C# compiler.
param([string]$OutFile = (Join-Path $PSScriptRoot '..\IconTool.exe'))
$ErrorActionPreference = 'Stop'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
& $csc /nologo /codepage:65001 /target:winexe /platform:x64 /optimize+ /debug- /utf8output "/out:$OutFile" /r:System.dll /r:System.Core.dll /r:System.Web.Extensions.dll /r:System.Drawing.dll /r:System.Windows.Forms.dll (Join-Path $PSScriptRoot 'IconRules.cs') (Join-Path $PSScriptRoot 'IconTool.cs')
if ($LASTEXITCODE -ne 0) { throw "C# build failed ($LASTEXITCODE)" }
