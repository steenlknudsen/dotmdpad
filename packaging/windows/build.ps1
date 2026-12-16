#Requires -Version 5.1
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$targetDir = Join-Path $root 'target'
$previousPayload = $env:DOTMDPAD_SETUP_PAYLOAD

Push-Location -LiteralPath $root
try {
    $rustInfo = & rustc -vV
    if ($LASTEXITCODE -ne 0) { throw 'Could not identify the Rust toolchain.' }
    $target = ($rustInfo | Where-Object { $_ -like 'host: *' }) -replace '^host: ', ''
    if ($target -notmatch '-pc-windows-msvc$') {
        throw 'Build the installer on Windows with a native Rust MSVC toolchain.'
    }

    & cargo build --locked --release --bin dotmdpad --target $target --target-dir $targetDir
    if ($LASTEXITCODE -ne 0) { throw 'Could not build dotMDpad.' }

    $release = Join-Path $targetDir "$target\release"
    $env:DOTMDPAD_SETUP_PAYLOAD = Join-Path $release 'dotmdpad.exe'
    $output = Join-Path $release 'installer'
    New-Item -ItemType Directory -Force -Path $output | Out-Null
    $setup = Join-Path $output 'dotmdpad-setup.exe'
    & rustc --edition 2024 --target $target --crate-name dotmdpad_setup `
        -C opt-level=s -C strip=symbols -C "link-arg=/MANIFESTUAC:level='asInvoker'" `
        -o $setup (Join-Path $PSScriptRoot 'setup.rs')
    if ($LASTEXITCODE -ne 0) { throw 'Could not build dotMDpad Setup.' }

    Write-Output $setup
} finally {
    $env:DOTMDPAD_SETUP_PAYLOAD = $previousPayload
    Pop-Location
}
