# Run from the checkout root after a release build. WiX 3.14 is on the CI image.
param(
    [string]$Tools = "$env:WIX\bin",
    [string]$Binary = "target\release\breezerdp.exe",
    [string]$Output = "package"
)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath "$Tools\candle.exe")) {
    $Tools = "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin"
}
$Binary = (Resolve-Path -LiteralPath $Binary).Path
$Version = (& $Binary --version).Split(" ")[1]
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Expected an x.y.z version" }
$Work = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $Output -Force | Out-Null
New-Item -ItemType Directory -Path $Work | Out-Null
$Object = Join-Path $Work "breeze.wixobj"
$Msi = Join-Path $Output "BreezeRDP-$Version-x64.msi"
& "$Tools\candle.exe" -nologo -arch x64 "-dVersion=$Version" "-dBinary=$Binary" -out $Object packaging\windows.wxs
if ($LASTEXITCODE -ne 0) { throw "WiX compile failed" }
& "$Tools\light.exe" -nologo -spdb -out $Msi $Object
if ($LASTEXITCODE -ne 0) { throw "WiX link failed" }
Get-FileHash -LiteralPath $Msi
