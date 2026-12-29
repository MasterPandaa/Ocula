param(
    [ValidateSet("x64", "x86", "arm64")]
    [string]$Arch = "x64",
    [string]$Destination,
    [string]$Url,
    [string]$ExpectedSha256
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $Destination) {
    $Destination = switch ($Arch) {
        "x64"   { Join-Path $repoRoot "vendor\ffmpeg" }
        "x86"   { Join-Path $repoRoot "vendor\ffmpeg-x86" }
        "arm64" { Join-Path $repoRoot "vendor\ffmpeg-arm64" }
    }
}

if (-not $Url) {
    $Url = switch ($Arch) {
        "x64"   { "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip" }
        "arm64" { "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-n8.1-latest-winarm64-lgpl-shared-8.1.zip" }
        "x86"   { throw "No default BtbN URL for x86. Supply -Url pointing to a minimal LGPL x86 FFmpeg archive (see scripts/build-ffmpeg-minimal-lgpl.sh)." }
    }
}

$markerHeader = Join-Path $Destination "include\libavformat\avformat.h"
$markerLib = Join-Path $Destination "lib\avformat.lib"
if ((Test-Path $markerHeader) -and (Test-Path $markerLib)) {
    Write-Output "FFmpeg LGPL ($Arch) already present at $Destination"
    exit 0
}

$tmpRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("ocula_ffmpeg_" + [Guid]::NewGuid().ToString("N"))
$zipPath = Join-Path $tmpRoot "ffmpeg-lgpl.zip"
$extractDir = Join-Path $tmpRoot "extracted"

try {
    New-Item -ItemType Directory -Force -Path $tmpRoot | Out-Null
    Write-Output "Downloading FFmpeg LGPL ($Arch) from $Url ..."
    Invoke-WebRequest -Uri $Url -OutFile $zipPath -UseBasicParsing -TimeoutSec 300

    if ($ExpectedSha256) {
        $actualHash = (Get-FileHash -Algorithm SHA256 -Path $zipPath).Hash.ToLowerInvariant()
        if ($actualHash -ne $ExpectedSha256.ToLowerInvariant()) {
            throw "SHA-256 mismatch for $Url (expected $ExpectedSha256, got $actualHash)."
        }
        Write-Output "Verified SHA-256: $actualHash"
    }

    Write-Output "Extracting archive ..."
    Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force

    # Support both nested root folder (BtbN zips) and flat bin/include/lib archives (minimal CI zips).
    $sourceRoot = $extractDir
    if (-not (Test-Path (Join-Path $sourceRoot "include\libavformat\avformat.h"))) {
        $innerRoot = Get-ChildItem -Path $extractDir -Directory | Select-Object -First 1
        if (-not $innerRoot) {
            throw "Extracted FFmpeg archive did not contain bin/include/lib."
        }
        $sourceRoot = $innerRoot.FullName
    }

    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    foreach ($sub in @("bin", "include", "lib")) {
        $src = Join-Path $sourceRoot $sub
        if (-not (Test-Path $src)) {
            throw "Expected subdirectory '$sub' missing in FFmpeg archive."
        }
        $dst = Join-Path $Destination $sub
        if (Test-Path $dst) {
            Remove-Item -Recurse -Force $dst
        }
        Copy-Item -Recurse -Force -Path $src -Destination $dst
    }

    # Prune unused FFmpeg tools and libraries (avfilter, avdevice, ffmpeg/ffplay/ffprobe).
    $binDir = Join-Path $Destination "bin"
    if (Test-Path $binDir) {
        Get-ChildItem -Path $binDir -File |
            Where-Object { $_.Name -notmatch "^(avcodec|avformat|avutil|swscale|swresample)-.*\.dll$" } |
            Remove-Item -Force
    }

    if (-not (Test-Path $markerHeader)) {
        throw "FFmpeg LGPL verification failed after extraction (missing avformat.h)."
    }

    Write-Output "Installed FFmpeg LGPL ($Arch) shared build to $Destination"
}
finally {
    if (Test-Path $tmpRoot) {
        Remove-Item -Recurse -Force $tmpRoot -ErrorAction SilentlyContinue
    }
}
