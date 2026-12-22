$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$flags = @(
    '-C', 'target-feature=+crt-static',
    "--remap-path-prefix=$PSScriptRoot=.",
    "--remap-path-prefix=$env:USERPROFILE=/user"
)
if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$env:CARGO_HOME=/cargo" }
if ($env:RUSTUP_HOME) { $flags += "--remap-path-prefix=$env:RUSTUP_HOME=/rustup" }
$previous = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --release --locked --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed' }
    New-Item -ItemType Directory -Path .\dist -Force | Out-Null
    Copy-Item -LiteralPath .\target\x86_64-pc-windows-msvc\release\codex-switch.exe -Destination .\dist\CodexSwitch.exe -Force
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previous
}
