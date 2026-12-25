# Signs programs for Windows (Authenticode, SHA-256, with a time stamp) and checks the result.
# build.ps1 and Inno Setup call it; docs\SIGNING.md explains it.
#   powershell -ExecutionPolicy Bypass -File packaging\sign.ps1 -With store "a.exe" "b.exe"
#
# -With says where the certificate is:
#   store  in Windows' own certificate store, which is where a card reader, a USB key and Certum's
#          SimplySign Desktop show theirs. REWIND_SIGN_CERT is its thumbprint.
#   azure  Azure Artifact Signing. REWIND_SIGN_ENDPOINT, REWIND_SIGN_ACCOUNT and REWIND_SIGN_PROFILE
#          say which one. You're signed in through the Azure CLI (az login, or azure/login on GitHub).
#   test   nowhere: it makes one, uses it and throws it away. Nobody trusts such a signature. It only
#          shows that all the steps work.
#
# No key, certificate or password belongs in this repository, and this script never asks for one.
param(
    [Parameter(Mandatory = $true)][ValidateSet('store', 'azure', 'test')][string]$With,
    [Parameter(Mandatory = $true, ValueFromRemainingArguments = $true)][string[]]$Files
)
$ErrorActionPreference = 'Stop'
$name = "Aybarsatak's Rewind"
$url = 'https://github.com/Aybarsatak/Aybarsataks-Rewind'

function Get-SignTool {
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $t = Get-ChildItem "$kits\10.*\x64\signtool.exe" -ErrorAction SilentlyContinue | Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
    if (-not $t) { throw 'signtool.exe is missing. It comes with the Windows SDK, which the Visual Studio Installer can add.' }
    $t.FullName
}

# Time stamp servers are sometimes busy, so try a few times.
function Invoke-SignTool([string[]]$Options, [string]$File) {
    $tool = Get-SignTool
    foreach ($wait in 0, 5, 15) {
        Start-Sleep -Seconds $wait
        $said = & $tool sign /q /fd SHA256 @Options /td SHA256 /d $name /du $url $File
        if ($LASTEXITCODE -eq 0) { return }
        $said | Out-Host
    }
    throw "signtool couldn't sign $File"
}

$Files = $Files | ForEach-Object { (Resolve-Path -LiteralPath $_).Path }
switch ($With) {
    'store' {
        if (-not $env:REWIND_SIGN_CERT) { throw 'Set REWIND_SIGN_CERT to the thumbprint of your code signing certificate first.' }
        $thumb = $env:REWIND_SIGN_CERT -replace '[^0-9a-fA-F]', ''
        $time = if ($env:REWIND_SIGN_TIME) { $env:REWIND_SIGN_TIME } else { 'http://time.certum.pl' }
        foreach ($f in $Files) { Invoke-SignTool @('/sha1', $thumb, '/tr', $time) $f }
    }
    'azure' {
        foreach ($v in 'REWIND_SIGN_ENDPOINT', 'REWIND_SIGN_ACCOUNT', 'REWIND_SIGN_PROFILE') {
            if (-not [Environment]::GetEnvironmentVariable($v)) { throw "Set $v first, see docs\SIGNING.md." }
        }
        if (-not (Get-Command Invoke-ArtifactSigning -ErrorAction SilentlyContinue)) { throw "Microsoft's signing module is missing: Install-Module ArtifactSigning -Scope CurrentUser" }
        $how = @{
            Endpoint = $env:REWIND_SIGN_ENDPOINT; CodeSigningAccountName = $env:REWIND_SIGN_ACCOUNT; CertificateProfileName = $env:REWIND_SIGN_PROFILE
            FileDigest = 'SHA256'; TimestampRfc3161 = 'http://timestamp.acs.microsoft.com'; TimestampDigest = 'SHA256'; Description = $name; DescriptionUrl = $url
        }
        # Only the Azure CLI's sign-in counts. Looking for the others would take a while.
        foreach ($c in 'Environment', 'WorkloadIdentity', 'ManagedIdentity', 'SharedTokenCache', 'VisualStudio', 'VisualStudioCode', 'AzurePowerShell', 'AzureDeveloperCli', 'InteractiveBrowser') { $how["Exclude${c}Credential"] = $true }
        foreach ($f in $Files) { Invoke-ArtifactSigning @how -Files $f }
    }
    'test' {
        $who = if ($env:REWIND_SIGN_TESTNAME) { $env:REWIND_SIGN_TESTNAME } else { 'Rewind test (not trusted)' }
        $rsa = New-Object Security.Cryptography.RSACng 3072
        $ask = New-Object Security.Cryptography.X509Certificates.CertificateRequest "CN=$who", $rsa, ([Security.Cryptography.HashAlgorithmName]::SHA256), ([Security.Cryptography.RSASignaturePadding]::Pkcs1)
        $use = New-Object Security.Cryptography.OidCollection
        [void]$use.Add((New-Object Security.Cryptography.Oid '1.3.6.1.5.5.7.3.3')) # code signing
        $ask.CertificateExtensions.Add((New-Object Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension $use, $true))
        $cert = $ask.CreateSelfSigned([DateTimeOffset]::Now.AddDays(-1), [DateTimeOffset]::Now.AddDays(1))
        $pass = [Guid]::NewGuid().ToString('N')
        $pfx = Join-Path ([IO.Path]::GetTempPath()) "rewind-test-$pass.pfx"
        try {
            [IO.File]::WriteAllBytes($pfx, $cert.Export('Pfx', $pass))
            foreach ($f in $Files) { Invoke-SignTool @('/f', $pfx, '/p', $pass, '/tr', 'http://timestamp.digicert.com') $f }
        } finally {
            Remove-Item -LiteralPath $pfx -Force -ErrorAction SilentlyContinue
        }
    }
}

# Trust nothing that wasn't looked at afterwards.
foreach ($f in $Files) {
    $s = Get-AuthenticodeSignature -LiteralPath $f
    if (-not $s.SignerCertificate) { throw "$f has no signature" }
    if (-not $s.TimeStamperCertificate) { throw "$f has no time stamp, so its signature would end with the certificate" }
    if ($With -eq 'test') {
        # A test certificate can't be trusted, but the file has to be the one that was signed.
        if ($s.Status -ne 'UnknownError') { throw "$f`: $($s.Status), $($s.StatusMessage)" }
    } else {
        & (Get-SignTool) verify /q /pa /all /tw $f
        if ($LASTEXITCODE -ne 0 -or $s.Status -ne 'Valid') { throw "Windows doesn't accept the signature of $f`: $($s.StatusMessage)" }
    }
    "signed: $(Split-Path -Leaf $f), by $($s.SignerCertificate.GetNameInfo('SimpleName', $false))"
}
