param(
    [string]$MsixPath,
    [string]$Subject = "CN=OculaDev"
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$msixRoot = Join-Path $repoRoot "target\msix"
if (-not $MsixPath) {
    $MsixPath = Join-Path $msixRoot "Ocula_0.1.0.0_x64.msix"
}
if (-not (Test-Path $MsixPath)) {
    throw "MSIX package not found at $MsixPath. Run build-msix.ps1 first."
}

$signtool = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Recurse -Filter "signtool.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "\\x64\\" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1
if (-not $signtool) {
    throw "signtool.exe (x64) not found under Windows Kits 10."
}

$cert = Get-ChildItem "Cert:\CurrentUser\My" |
    Where-Object { $_.Subject -eq $Subject -and $_.HasPrivateKey } |
    Sort-Object NotAfter -Descending |
    Select-Object -First 1

if (-not $cert) {
    Write-Output "Creating self-signed code-signing certificate for $Subject ..."
    $cert = New-SelfSignedCertificate `
        -Type Custom `
        -Subject $Subject `
        -KeyUsage DigitalSignature `
        -FriendlyName "Ocula Local Dev Signing" `
        -CertStoreLocation "Cert:\CurrentUser\My" `
        -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
}

$cerPath = Join-Path $msixRoot "OculaDev.cer"
Export-Certificate -Cert $cert -FilePath $cerPath -Force | Out-Null
Write-Output "Exported public certificate: $cerPath"

Write-Output "Signing $MsixPath ..."
& $signtool.FullName sign /fd SHA256 /sha1 $cert.Thumbprint $MsixPath
if ($LASTEXITCODE -ne 0) {
    throw "signtool failed with exit code $LASTEXITCODE."
}

Write-Output "Signed MSIX successfully with thumbprint $($cert.Thumbprint)"
