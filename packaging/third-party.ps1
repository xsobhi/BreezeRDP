# Writes the licence texts of everything that is in the Windows program.
param([Parameter(Mandatory)][string]$Output)
$ErrorActionPreference = 'Stop'
$Meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | Out-String | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }
$Nodes = @{}; foreach ($n in $Meta.resolve.nodes) { $Nodes[$n.id] = $n }
$Crates = @{}; foreach ($p in $Meta.packages) { $Crates[$p.id] = $p }
# From our own package along what is linked in, without build and test tools.
$Seen = @{}; $Next = [System.Collections.Queue]::new(); $Next.Enqueue($Meta.resolve.root)
while ($Next.Count) {
    $id = $Next.Dequeue()
    if ($Seen[$id]) { continue }
    $Seen[$id] = $true
    foreach ($d in $Nodes[$id].deps) {
        if ($d.dep_kinds | Where-Object { -not $_.kind }) { $Next.Enqueue($d.pkg) }
    }
}
$Used = $Seen.Keys | Where-Object { $_ -ne $Meta.resolve.root } | ForEach-Object { $Crates[$_] } | Sort-Object name, version
$Names = '^(licen[cs]e|copying|copyright|notice|unlicense|ofl|ufl)'
$Texts = [ordered]@{}; $Without = @()
function Add-Text([string]$Path, [string]$For) {
    $text = ([System.IO.File]::ReadAllText($Path) -replace "`r`n", "`n").Trim()
    if (-not $text) { return }
    if (-not $Texts.Contains($text)) { $Texts[$text] = [System.Collections.Generic.List[string]]::new() }
    if (-not $Texts[$text].Contains($For)) { $Texts[$text].Add($For) }
}
$Rust = Join-Path (rustc --print sysroot) 'share\doc\rust'
$Std = Get-ChildItem $Rust -File -ErrorAction SilentlyContinue | Where-Object Name -match '^(LICENSE-|COPYRIGHT$)'
if (-not $Std) { $Std = Get-ChildItem $Rust -Recurse -File | Where-Object Name -match '^(MIT|Apache-2.0)\.txt$' }
if (-not $Std) { throw "No licence of the Rust standard library in $Rust" }
$Std | ForEach-Object { Add-Text $_.FullName "Rust standard library" }
foreach ($c in $Used) {
    $folder = Split-Path $c.manifest_path
    $files = @(Get-ChildItem $folder -Recurse -Depth 2 -File | Where-Object {
        $_.BaseName -match $Names -and $_.Extension -notin '.rs', '.py', '.html', '.toml' })
    if ($c.license_file) { $files += Get-Item (Join-Path $folder $c.license_file) }
    if (-not $files) { $Without += $c }
    $files | ForEach-Object { Add-Text $_.FullName "$($c.name) $($c.version)" }
}
$out = [System.Text.StringBuilder]::new()
[void]$out.AppendLine("BreezeRDP contains the parts below. Generated from the crates of this build by packaging/third-party.ps1.`n")
foreach ($c in $Used) { [void]$out.AppendLine("$($c.name) $($c.version): $(if ($c.license) { $c.license } else { 'see its text' })  $($c.repository)") }
if ($Without) {
    [void]$out.AppendLine("`n$('=' * 78)`nThese came without a licence file. Their authors chose the licence named above,`nwhose text is further down among the others.`n")
    foreach ($c in $Without) { [void]$out.AppendLine("$($c.name) $($c.version), by $(($c.authors -join ', ') -replace '\s*<[^>]*>', '')") }
}
foreach ($t in $Texts.Keys) {
    [void]$out.AppendLine("`n$('=' * 78)`n$($Texts[$t] -join ', ')`n$('-' * 78)`n$t")
}
[System.IO.File]::WriteAllText($Output, ($out.ToString() -replace "`r?`n", "`r`n"), [System.Text.UTF8Encoding]::new($true))
"$($Used.Count) crates, $($Texts.Count) texts, without a file: $(($Without | ForEach-Object { "$($_.name) ($($_.license))" }) -join ', ')"
