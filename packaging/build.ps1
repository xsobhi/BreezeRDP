# The release build. Paths of the machine that builds stay out of the program.
$ErrorActionPreference = 'Stop'
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$CargoHome=cargo"
    "--remap-path-prefix=$((Get-Location).Path)=breezerdp"
) -join [char]0x1f
# The same for the parts written in C (Opus).
$env:CFLAGS = "/d1trimfile:$CargoHome\registry\src\"
cargo build --release --locked @args
exit $LASTEXITCODE
