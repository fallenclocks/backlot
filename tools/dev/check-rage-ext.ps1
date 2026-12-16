param([Parameter(Mandatory = $true)][string]$RageExtRoot)
$ErrorActionPreference = 'Stop'
$external = (Resolve-Path -LiteralPath $RageExtRoot).Path
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$adapter = Join-Path $PSScriptRoot 'rage-ext-replay.rs'
$scratch = Join-Path $env:TEMP 'backlot-replay-cache'
$manifest = Join-Path $scratch 'Cargo.toml'
$oldTarget = $env:CARGO_TARGET_DIR
$oldChecker = $env:BACKLOT_RAGE_EXT_CHECKER
try {
    New-Item -ItemType Directory -Path $scratch -Force | Out-Null
    $env:CARGO_TARGET_DIR = Join-Path $scratch 'target'
    $ErrorActionPreference = 'Continue'
    cargo test --locked --manifest-path (Join-Path $external 'Cargo.toml') --test check offline_handoff -- --exact
    if ($LASTEXITCODE -ne 0) { throw 'External project checker failed' }
    $ErrorActionPreference = 'Stop'
    @"
[workspace]
[package]
name = "backlot-replay"
version = "0.0.0"
edition = "2021"
[[bin]]
name = "backlot-replay"
path = '$adapter'
[dependencies]
rage-ext-host = { path = '$external' }
serde_json = "1"
"@ | Set-Content -LiteralPath $manifest -Encoding UTF8
    $lock = Join-Path $scratch 'Cargo.lock'
    Copy-Item -LiteralPath (Join-Path $external 'Cargo.lock') -Destination $lock -Force
    @'

[[package]]
name = "backlot-replay"
version = "0.0.0"
dependencies = [
 "rage-ext-host",
 "serde_json",
]
'@ | Add-Content -LiteralPath $lock -Encoding UTF8
    $ErrorActionPreference = 'Continue'
    cargo build --locked --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { throw 'External replay adapter build failed' }
    $env:BACKLOT_RAGE_EXT_CHECKER = Join-Path $env:CARGO_TARGET_DIR 'debug\backlot-replay.exe'
    $env:CARGO_TARGET_DIR = Join-Path $root 'target'
    cargo test --locked --manifest-path (Join-Path $root 'Cargo.toml') -p backlot-native rage_ext_caller_parity -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Backlot streaming comparison failed' }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:BACKLOT_RAGE_EXT_CHECKER = $oldChecker
}


