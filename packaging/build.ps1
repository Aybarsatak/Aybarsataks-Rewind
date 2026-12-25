# Builds Rewind and packs the files of a release into release\. GitHub runs the same script
# (.github\workflows\release.yml) as you do on your own PC:
#   powershell -ExecutionPolicy Bypass -File packaging\build.ps1               not signed for Windows
#   powershell -ExecutionPolicy Bypass -File packaging\build.ps1 -Sign store   signed, see sign.ps1 and docs\SIGNING.md
# It needs Rust, Inno Setup 6 and, to sign, the Windows SDK.
#
# SignPath signs on its own computers. There it goes in turns: -Step files, have release\sign signed,
# -Step setup, have the setup signed, -Step check.
param(
    [ValidateSet('none', 'store', 'azure', 'signpath', 'test')][string]$Sign = 'none',
    [ValidateSet('all', 'files', 'setup', 'check')][string]$Step = 'all',
    # A rewind.exe that is built already.
    [string]$Exe
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path -Parent $PSScriptRoot
$out = "$root\release"
$stage = "$out\stage"
$hand = "$out\sign"
$version = [regex]::Match((Get-Content -Raw "$root\Cargo.toml"), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
$setup = "$out\Aybarsataks-Rewind-Setup-$version.exe"
$zip = "$out\Aybarsataks-Rewind-v$version-windows-x64.zip"
$shell = (Get-Process -Id $PID).Path

# The FFmpeg that comes with Rewind is an official build, and always exactly this one.
$ffmpeg = @{
    Url = 'https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build.zip'
    Zip = 'f9a83be8f97b8989a223a15e4af234accd0842bacf7c126af5a3aae759785e48'
    Exe = '3ab4a9c404504ebff6662d6a48661db952f88ee7fb7d5949a711cad7a763b2cf'
}

function Get-Sum([string]$File) { (Get-FileHash -Algorithm SHA256 -LiteralPath $File).Hash.ToLower() }

# Puts ffmpeg.exe and its LICENSE into release\ffmpeg.
function Get-FFmpeg {
    $keep = "$out\ffmpeg"
    if ((Test-Path "$keep\LICENSE") -and (Test-Path "$keep\ffmpeg.exe") -and (Get-Sum "$keep\ffmpeg.exe") -eq $ffmpeg.Exe) { return }
    New-Item -ItemType Directory -Force $keep | Out-Null
    # winget install Gyan.FFmpeg brings the same file.
    $from = Get-Item "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\Gyan.FFmpeg_*\ffmpeg-*-full_build\bin\ffmpeg.exe" -ErrorAction SilentlyContinue | Where-Object { (Get-Sum $_.FullName) -eq $ffmpeg.Exe } | Select-Object -First 1
    if (-not $from) {
        $tmp = "$out\ffmpeg.zip"
        Write-Host 'Downloading FFmpeg'
        Invoke-WebRequest -UseBasicParsing -Uri $ffmpeg.Url -OutFile $tmp
        if ((Get-Sum $tmp) -ne $ffmpeg.Zip) { Remove-Item $tmp; throw "The downloaded FFmpeg isn't the one it should be" }
        Expand-Archive -LiteralPath $tmp -DestinationPath "$keep\zip" -Force
        Remove-Item $tmp
        $from = Get-Item "$keep\zip\ffmpeg-*\bin\ffmpeg.exe"
    }
    Copy-Item -LiteralPath $from.FullName "$keep\ffmpeg.exe"
    Copy-Item -LiteralPath "$($from.Directory.Parent.FullName)\LICENSE" "$keep\LICENSE"
    if (Test-Path "$keep\zip") { Remove-Item -Recurse -Force "$keep\zip" }
    if ((Get-Sum "$keep\ffmpeg.exe") -ne $ffmpeg.Exe) { throw "ffmpeg.exe isn't the one it should be" }
}

function Invoke-Sign([string[]]$Files) {
    & $shell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\sign.ps1" -With $Sign @Files | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'signing failed' }
}

# Runs Inno Setup and says whether it worked.
function Invoke-Inno {
    $inno = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $inno) { throw 'Inno Setup 6 is missing: https://jrsoftware.org/isdl.php' }
    $a = @('/Q', "/DAppVersion=$version")
    if ($Sign -eq 'signpath') { $a += '/DSigned=files' }
    elseif ($Sign -ne 'none') { $a += '/DSigned=tool', "/Srewind=`$q$shell`$q -NoProfile -ExecutionPolicy Bypass -File `$q$PSScriptRoot\sign.ps1`$q -With $Sign `$f" }
    & $inno @a "$PSScriptRoot\setup.iss" | Out-Host
    $LASTEXITCODE -eq 0
}

if (-not $version) { throw 'Cargo.toml has no version' }
Write-Host "Rewind $version, signing: $Sign"

if ($Step -in 'all', 'files') {
    if (-not $Exe) {
        Push-Location $root
        try { cargo build --release --locked; if ($LASTEXITCODE -ne 0) { throw 'the build failed' } } finally { Pop-Location }
        $Exe = "$(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" })\release\rewind.exe"
    }
    # What only test builds know must not get out.
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($Exe))
    foreach ($t in 'REWIND_UI', 'REWIND_STAGE', 'REWIND_OPENED', 'REWIND_PICK', 'REWIND_CLIPPED', 'REWIND_TEST_SIGNER', 'REWIND_TEST_KEY') { if ($text.Contains($t)) { throw "This is a test build ($t is in it)" } }
    $is = (Get-Item -LiteralPath $Exe).VersionInfo.ProductVersion
    if ($is -ne $version) { throw "rewind.exe is version $is" }

    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force $stage | Out-Null
    Get-FFmpeg
    Copy-Item -LiteralPath $Exe "$stage\Rewind.exe"
    Copy-Item "$out\ffmpeg\ffmpeg.exe" "$stage\ffmpeg.exe"
    Copy-Item "$out\ffmpeg\LICENSE" "$stage\FFmpeg-LICENSE.txt"
    Copy-Item "$PSScriptRoot\FFmpeg-SOURCE.txt" "$stage\FFmpeg-SOURCE.txt"
    Copy-Item "$root\README.md" "$stage\README.txt"
    Copy-Item "$root\LICENSE" "$stage\LICENSE.txt"
    if ($Sign -eq 'signpath') {
        # SignPath only signs what was built from this source, so ffmpeg.exe stays as it is. The first
        # run of Inno Setup writes down the uninstaller that has to be signed, and stops there.
        if (Test-Path $hand) { Remove-Item -Recurse -Force $hand }
        New-Item -ItemType Directory -Force $hand | Out-Null
        Copy-Item "$stage\Rewind.exe" $hand
        Write-Host 'Inno Setup hands over its uninstaller now. The error it stops with is expected.'
        [void](Invoke-Inno)
        if (-not (Test-Path "$hand\uninst*.e32")) { throw "Inno Setup didn't write down its uninstaller" }
        Write-Host "Have the files in $hand signed, then go on with -Step setup"
    } elseif ($Sign -ne 'none') {
        Invoke-Sign "$stage\Rewind.exe", "$stage\ffmpeg.exe"
    }
}

if ($Step -in 'all', 'setup') {
    if ($Sign -eq 'signpath') { Copy-Item "$hand\Rewind.exe" "$stage\Rewind.exe" -Force }
    foreach ($f in $setup, "$setup.sig", $zip) { if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f } }
    if (-not (Invoke-Inno)) { throw 'Inno Setup failed' }
    Compress-Archive -Path "$stage\*" -DestinationPath $zip -CompressionLevel Optimal
}

if ($Step -in 'all', 'check') {
    if ($Sign -ne 'none') {
        foreach ($f in "$stage\Rewind.exe", $setup) {
            $s = Get-AuthenticodeSignature -LiteralPath $f
            $good = if ($Sign -eq 'test') { 'UnknownError' } else { 'Valid' }
            if ($s.Status -ne $good -or -not $s.TimeStamperCertificate) { throw "$f`: $($s.Status), $($s.StatusMessage)" }
        }
    }
    $list = foreach ($f in $setup, $zip) { "$(Get-Sum $f)  $(Split-Path -Leaf $f)" }
    [IO.File]::WriteAllText("$out\SHA256SUMS.txt", ($list -join "`n") + "`n")
    $list
}
