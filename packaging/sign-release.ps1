# Signs a setup file so Rewind's updater accepts it. Writes <setup>.sig next to it.
#   powershell -File packaging\sign-release.ps1 -Setup release\Aybarsataks-Rewind-Setup-3.0.0.exe -Version 3.0.0
# The private key never belongs in this repository. Only the public half is in src\update.rs.
param(
    [Parameter(Mandatory = $true)][string]$Setup,
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$KeyFile = "$env:USERPROFILE\.rewind-release\signing-key.txt"
)
$ErrorActionPreference = 'Stop'
$sum = (Get-FileHash -Algorithm SHA256 $Setup).Hash.ToLower()
$text = [Text.Encoding]::UTF8.GetBytes("rewind-update`n$Version`n$sum`n")
$blob = [Convert]::FromBase64String((Get-Content -Raw $KeyFile).Trim())
$key = [Security.Cryptography.CngKey]::Import($blob, [Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
$ec = New-Object Security.Cryptography.ECDsaCng $key
$ec.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
[IO.File]::WriteAllText("$Setup.sig", [Convert]::ToBase64String($ec.SignData($text)))
"$sum  $(Split-Path -Leaf $Setup)"
