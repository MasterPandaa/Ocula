param(
    [Parameter(Mandatory = $true)]
    [string[]]$Files,

    [ValidateSet("Pfx", "CertStore", "DevSelfSigned", "AzureTrustedSigning")]
    [string]$Mode = "Pfx",

    [string]$PfxPath,
    [string]$Thumbprint,
    [string]$DlibPath,
    [string]$MetadataPath,
    [string]$CertStoreLocation = "Cert:\CurrentUser\My",
    [string]$DevSubject = "CN=OculaDev",
    [string]$TimestampUrl = "http://timestamp.digicert.com",
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

foreach ($file in $Files) {
    if (-not (Test-Path $file)) {
        throw "File to sign not found: $file"
    }
}

$signtool = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Recurse -Filter "signtool.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "\\x64\\" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1
if (-not $signtool) {
    throw "signtool.exe (x64) not found under Windows Kits 10."
}

$signArgs = @("sign", "/fd", "SHA256")
if ($TimestampUrl -and $Mode -ne "DevSelfSigned") {
    $effectiveTs = if ($Mode -eq "AzureTrustedSigning" -and $TimestampUrl -eq "http://timestamp.digicert.com") {
        "http://timestamp.acs.microsoft.com"
    } else {
        $TimestampUrl
    }
    $signArgs += @("/td", "SHA256", "/tr", $effectiveTs)
}

switch ($Mode) {
    "Pfx" {
        if (-not $PfxPath) {
            if ($DryRun) {
                $PfxPath = "<PATH_TO_CERT.pfx>"
            } else {
                throw "Parameter -PfxPath is required when -Mode Pfx."
            }
        }
        if (-not $DryRun -and -not (Test-Path $PfxPath)) {
            throw "PFX certificate not found: $PfxPath"
        }
        if (-not $DryRun -and -not $env:OCULA_PFX_PASSWORD) {
            throw "Environment variable OCULA_PFX_PASSWORD must be set for PFX signing (never pass passwords on the CLI)."
        }
        $signArgs += @("/f", $PfxPath)
    }
    "CertStore" {
        if (-not $Thumbprint) {
            if ($DryRun) {
                $Thumbprint = "<CERT_THUMBPRINT_SHA1>"
            } else {
                throw "Parameter -Thumbprint is required when -Mode CertStore."
            }
        }
        $signArgs += @("/sha1", $Thumbprint)
    }
    "AzureTrustedSigning" {
        if (-not $DlibPath) {
            if ($DryRun) {
                $DlibPath = "<PATH_TO_Azure.CodeSigning.Dlib.dll>"
            } else {
                throw "Parameter -DlibPath is required when -Mode AzureTrustedSigning."
            }
        }
        if (-not $MetadataPath) {
            if ($DryRun) {
                $MetadataPath = "<PATH_TO_azure-trusted-signing.metadata.json>"
            } else {
                throw "Parameter -MetadataPath is required when -Mode AzureTrustedSigning."
            }
        }
        if (-not $DryRun -and -not (Test-Path $DlibPath)) {
            throw "Azure Trusted Signing dlib not found: $DlibPath"
        }
        if (-not $DryRun -and -not (Test-Path $MetadataPath)) {
            throw "Azure Trusted Signing metadata JSON not found: $MetadataPath"
        }
        $signArgs += @("/dlib", $DlibPath, "/dmdf", $MetadataPath)
    }
    "DevSelfSigned" {
        if ($DryRun) {
            $signArgs += @("/sha1", "<DEV_SELFSIGNED_THUMBPRINT>")
        } else {
            $cert = Get-ChildItem $CertStoreLocation |
                Where-Object { $_.Subject -eq $DevSubject -and $_.HasPrivateKey } |
                Sort-Object NotAfter -Descending |
                Select-Object -First 1
            if (-not $cert) {
                throw "No self-signed dev certificate found matching '$DevSubject' in $CertStoreLocation."
            }
            $signArgs += @("/sha1", $cert.Thumbprint)
        }
    }
}

foreach ($file in $Files) {
    $resolved = (Resolve-Path $file).Path
    if ($DryRun) {
        $preview = "$($signtool.FullName) $($signArgs -join ' ') $(if ($Mode -eq 'Pfx') { '/p <OCULA_PFX_PASSWORD>' }) `"$resolved`""
        Write-Output "[DRY-RUN] $preview"
        Write-Output "[DRY-RUN] $($signtool.FullName) verify /pa `"$resolved`""
        continue
    }

    $invokeArgs = @($signArgs)
    if ($Mode -eq "Pfx") {
        $invokeArgs += @("/p", $env:OCULA_PFX_PASSWORD)
    }
    $invokeArgs += $resolved

    Write-Output "Signing $resolved ..."
    & $signtool.FullName @invokeArgs
    if ($LASTEXITCODE -ne 0) {
        throw "signtool sign failed for $resolved (exit $LASTEXITCODE)."
    }

    Write-Output "Verifying signature on $resolved ..."
    & $signtool.FullName verify /pa $resolved
    if ($LASTEXITCODE -ne 0) {
        throw "signtool verify failed for $resolved (exit $LASTEXITCODE)."
    }
}

Write-Output "Signing workflow complete ($($Files.Count) file(s), mode=$Mode, dry_run=$DryRun)."
