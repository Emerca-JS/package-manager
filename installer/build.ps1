param([string]$Compiler = "makensis.exe")
$ErrorActionPreference = "Stop"
Push-Location (Join-Path $PSScriptRoot "..")
try {
    cargo build --release --locked
    if ($LASTEXITCODE) { throw "Cargo release build failed" }
    New-Item -ItemType Directory -Force target/dist | Out-Null
    & $Compiler /V2 installer/emerca.nsi
    if ($LASTEXITCODE) { throw "NSIS build failed" }
} finally {
    Pop-Location
}
