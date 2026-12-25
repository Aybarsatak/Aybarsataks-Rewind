# Makes a finished version public. Run it on your own PC, because it needs the key that Rewind's updater
# trusts, and that key never leaves this PC (see sign-release.ps1).
#   powershell -ExecutionPolicy Bypass -File packaging\publish.ps1          takes the draft that GitHub built from the tag
#   powershell -ExecutionPolicy Bypass -File packaging\publish.ps1 -Local   takes what packaging\build.ps1 made here, for
#                                                                           when your certificate only works on this PC
param([switch]$Local, [switch]$Yes, [string]$KeyFile = "$env:USERPROFILE\.rewind-release\signing-key.txt")
$ErrorActionPreference = 'Stop'
$repo = 'Aybarsatak/Aybarsataks-Rewind'
$root = Split-Path -Parent $PSScriptRoot
$version = [regex]::Match((Get-Content -Raw "$root\Cargo.toml"), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
$tag = "v$version"

function Invoke-Gh {
    & gh @args
    if ($LASTEXITCODE -ne 0) { throw "gh $($args[0]) $($args[1]) failed" }
}

$dir = "$root\release"
if ($Local) {
    # A release's tag points to what is on GitHub, so that has to be what was built here.
    if (git -C $root status --porcelain) { throw 'There are changes that are not committed' }
    git -C $root fetch -q origin main
    if ((git -C $root rev-parse HEAD) -ne (git -C $root rev-parse origin/main)) { throw 'Push your commits to main first' }
} else {
    $r = Invoke-Gh release view $tag -R $repo --json isDraft | ConvertFrom-Json
    if (-not $r.isDraft) { throw "$tag is public already" }
    $dir = "$root\release\$tag"
    Invoke-Gh release download $tag -R $repo --dir $dir --clobber
}
$setup = "$dir\Aybarsataks-Rewind-Setup-$version.exe"
$zip = "$dir\Aybarsataks-Rewind-$tag-windows-x64.zip"

foreach ($line in Get-Content "$dir\SHA256SUMS.txt") {
    $sum, $name = $line -split '\s+', 2
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath "$dir\$name").Hash -ne $sum) { throw "$name doesn't match SHA256SUMS.txt" }
}
if (-not $Local) {
    # GitHub vouches for having built exactly these files from this tag, with the workflow in the repository.
    foreach ($f in $setup, $zip) { Invoke-Gh attestation verify $f -R $repo --source-ref "refs/tags/$tag" --signer-workflow "$repo/.github/workflows/release.yml" --deny-self-hosted-runners | Out-Null }
    'GitHub built these files from the tag'
}

# Who Windows says a file is from. Nothing if it isn't signed.
function Get-Publisher([string]$File) {
    $s = Get-AuthenticodeSignature -LiteralPath $File
    if ($s.Status -eq 'Valid') { return $s.SignerCertificate.GetNameInfo('SimpleName', $false) }
    if ($s.Status -ne 'NotSigned') { throw "The Windows signature of $(Split-Path -Leaf $File) is not good: $($s.StatusMessage)" }
}
$by = Get-Publisher $setup
if ($by) { "Windows shows as its publisher: $by" } else { 'The setup is not signed for Windows, so SmartScreen warns about it (docs\SIGNING.md)' }
$installed = "$env:LOCALAPPDATA\Programs\Aybarsataks Rewind\Rewind.exe"
$before = if (Test-Path -LiteralPath $installed) { Get-Publisher $installed }
if ($before -and $before -ne $by) { "The Rewind on this PC is signed by $before. Copies like that only take this update if ALSO_BY in src\update.rs allows it (docs\SIGNING.md)." }

& "$PSScriptRoot\sign-release.ps1" -Setup $setup -Version $version -KeyFile $KeyFile | Out-Null
if (-not (Test-Path "$setup.sig")) { throw 'The signature for the updater is missing' }

if (-not $Yes -and (Read-Host "Publish Rewind $version now? Every copy will offer it. (yes/no)") -ne 'yes') { 'Nothing was published'; return }
if ($Local) {
    Invoke-Gh release create $tag -R $repo --draft --target (git -C $root rev-parse HEAD) --title "Aybarsatak's Rewind $version" --notes-file "$PSScriptRoot\NOTES.md" $setup $zip "$dir\SHA256SUMS.txt" | Out-Null
}
# The updater needs both files, so the signature goes up while nobody can see the release yet.
Invoke-Gh release upload $tag "$setup.sig" -R $repo --clobber
Invoke-Gh release edit $tag -R $repo --draft=false --latest
