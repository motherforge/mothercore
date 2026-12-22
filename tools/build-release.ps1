<#
  Builds the release runtime and launcher as they are published: fat LTO and one
  codegen unit (Cargo.toml [profile.release]) and x86-64-v3 code (AVX2, BMI2, FMA,
  MOVBE), the CPU level linux/build.sh builds for. Such a processor is an Intel
  Haswell (2013) or an AMD Zen (2017) or later.

  Usage:  powershell -ExecutionPolicy Bypass -File tools\build-release.ps1 [-Offline]
          powershell -ExecutionPolicy Bypass -File tools\package.ps1 -Out <folder>

  A RUSTFLAGS already set wins; set it empty to build for the baseline x86-64 level.
  The build goes to target\release, like a plain `cargo build --release`. The code
  differs, so switching between the two rebuilds every crate.
  The cargo home folder (the user's home folder by default) is written as "cargo" in the
  binaries, whatever RUSTFLAGS says: panic messages name the dependencies' source files.
  (x86-64-v3 release builds, as Tequila's scripts\build-release.ps1 makes them;
  GPL-3.0-or-later, see NOTICE.)
#>
param([switch]$Offline)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
if ($null -eq $env:RUSTFLAGS) { $env:RUSTFLAGS = '-C target-cpu=x86-64-v3' }
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$flags = @($env:RUSTFLAGS -split '\s+' | Where-Object { $_ }) + "--remap-path-prefix=$cargoHome=cargo"
Write-Host "rustc flags: $flags"

$cargoArgs = @('build', '--release', '--locked', '-p', 'mothercore', '-p', 'mothercore-launcher')
if ($Offline) { $cargoArgs += '--offline' }

# RUSTFLAGS splits at spaces, which a home folder may have; this form does not, and cargo
# takes it over RUSTFLAGS.
$encodedBefore = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f

Push-Location -LiteralPath $repo
try {
    # cargo reports its progress on stderr. When this script's output is redirected, Windows
    # PowerShell 5.1 turns each such line into an error, which 'Stop' would end the build at:
    # the exit code decides instead.
    $ErrorActionPreference = 'Continue'
    & cargo @cargoArgs
    $code = $LASTEXITCODE
} finally {
    $ErrorActionPreference = 'Stop'
    $env:CARGO_ENCODED_RUSTFLAGS = $encodedBefore
    Pop-Location
}
if ($code -ne 0) { throw "cargo build failed with exit code $code" }
