param(
    [string]$Crate,
    [switch]$Clippy,
    [switch]$Release
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$env:PATH = "$env:USERPROFILE\.cargo\bin;$repoRoot\vendor\ffmpeg\bin;$env:PATH"

Push-Location $repoRoot
try {
    Write-Output "=== cargo fmt --all -- --check ==="
    & cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }

    if ($Crate) {
        if ($Clippy) {
            Write-Output "=== cargo clippy -p $Crate --all-targets -- -D warnings ==="
            & cargo clippy -p $Crate --all-targets -- -D warnings
            if ($LASTEXITCODE -ne 0) {
                exit $LASTEXITCODE
            }
        }
        Write-Output "=== cargo test -p $Crate --lib ==="
        & cargo test -p $Crate --lib
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }
    else {
        if ($Clippy) {
            Write-Output "=== cargo clippy --workspace --all-targets -- -D warnings ==="
            & cargo clippy --workspace --all-targets -- -D warnings
            if ($LASTEXITCODE -ne 0) {
                exit $LASTEXITCODE
            }
        }

        Write-Output "=== cargo build --workspace --all-targets ==="
        & cargo build --workspace --all-targets
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }

        Write-Output "=== cargo test --workspace ==="
        & cargo test --workspace
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }

        if ($Release) {
            Write-Output "=== cargo build --workspace --release ==="
            & cargo build --workspace --release
            if ($LASTEXITCODE -ne 0) {
                exit $LASTEXITCODE
            }
        }
    }

    Write-Output "VERIFY_FAST_OK"
}
finally {
    Pop-Location
}
