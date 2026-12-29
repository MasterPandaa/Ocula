$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$pyScript = Join-Path $scriptDir "build-brand-assets.py"

$python = Get-Command python -ErrorAction SilentlyContinue
if (-not $python) {
    throw "Python 3 with Pillow ('pip install pillow') is required to rebuild Ocula brand assets."
}

& $python.Source $pyScript
if ($LASTEXITCODE -ne 0) {
    throw "build-brand-assets.py failed with exit code $LASTEXITCODE."
}
