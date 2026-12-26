# Installer and zip. Run from the checkout root after packaging\build.ps1. WiX 3.14 is on the CI image.
param(
    [string]$Tools = "$env:WIX\bin",
    [string]$Binary = "target\release\breezerdp.exe",
    [string]$Output = "package",
    # SHA-1 thumbprint of a code signing certificate in the user's store, where
    # Certum's SimplySign Desktop puts it. Empty: unsigned.
    [string]$Certificate = $env:BREEZE_CERTIFICATE,
    [string]$Timestamp = "http://time.certum.pl"
)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath "$Tools\candle.exe")) {
    $Tools = "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin"
}
function Sign([string]$File) {
    if (-not $Certificate) { return }
    $Kits = "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe"
    $SignTool = (Get-Item $Kits | Sort-Object FullName | Select-Object -Last 1).FullName
    & $SignTool sign /sha1 $Certificate /fd sha256 /tr $Timestamp /td sha256 /d BreezeRDP $File
    if ($LASTEXITCODE -ne 0) { throw "Signing failed: $File" }
    & $SignTool verify /pa /tw $File
    if ($LASTEXITCODE -ne 0) { throw "The signature is not valid: $File" }
}
$Binary = (Resolve-Path -LiteralPath $Binary).Path
$Version = (& $Binary --version).Split(" ")[1]
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Expected an x.y.z version" }
Sign $Binary
$Work = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $Output -Force | Out-Null
New-Item -ItemType Directory -Path $Work | Out-Null
$Object = Join-Path $Work "breeze.wixobj"
$ThirdParty = Join-Path $Work "THIRD-PARTY.txt"
& "$PSScriptRoot\third-party.ps1" -Output $ThirdParty
$Msi = Join-Path $Output "BreezeRDP-$Version-x64.msi"
& "$Tools\candle.exe" -nologo -arch x64 "-dVersion=$Version" "-dBinary=$Binary" "-dThirdParty=$ThirdParty" -out $Object packaging\windows.wxs
if ($LASTEXITCODE -ne 0) { throw "WiX compile failed" }
& "$Tools\light.exe" -nologo -spdb -ext "$Tools\WixUIExtension.dll" -cultures:en-us -out $Msi $Object
if ($LASTEXITCODE -ne 0) { throw "WiX link failed" }
Sign $Msi
if (-not $Certificate) { Write-Warning "No certificate: the program and the installer are unsigned." }
$Zip = Join-Path $Output "BreezeRDP-$Version-windows-x64.zip"
Compress-Archive -Force -Path $Binary, README.md, LICENSE, $ThirdParty -DestinationPath $Zip
Get-FileHash -LiteralPath $Msi, $Zip
