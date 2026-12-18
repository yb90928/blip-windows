# Run in an x64 Windows Rust shell. MinGW users: extract to an ASCII path.
[CmdletBinding()]
param([string]$OutputDirectory = (Join-Path $PSScriptRoot 'dist-win'))
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Build this target on Windows.' }
if (!(Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Install Rust stable for Windows and the matching MSVC or MinGW C toolchain.'
}
$dest = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path (Join-Path $dest 'blip.exe')) { throw 'Select a new -OutputDirectory to keep your existing executable.' }
$previous = @{}
foreach ($key in 'BLIP_HOME','BLIP_CONFIG','BLIP_NO_UPDATE_CHECK','CARGO_PROFILE_RELEASE_STRIP') {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key,'Process')
}
Push-Location $PSScriptRoot
try {
    $env:BLIP_HOME = Join-Path ([IO.Path]::GetTempPath()) ('blip-check-' + [guid]::NewGuid())
    $env:BLIP_CONFIG = Join-Path $env:BLIP_HOME 'config.json'
    $env:BLIP_NO_UPDATE_CHECK = '1'
    $env:CARGO_PROFILE_RELEASE_STRIP = 'symbols'
    $meta = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'cargo metadata failed' }
    cargo test --locked
    if ($LASTEXITCODE) { throw 'cargo test failed' }
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'cargo build failed' }
    $exe = Join-Path $meta.target_directory 'release\blip.exe'
    & $exe --doctor --offline --no-color
    if ($LASTEXITCODE) { throw 'offline doctor failed' }
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    Copy-Item -LiteralPath $exe,'LICENSE','WINDOWS.md' -Destination $dest
    Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $dest 'blip.exe')
} finally {
    Pop-Location
    foreach ($key in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
    }
}
