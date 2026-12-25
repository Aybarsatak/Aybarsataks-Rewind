# Signing Rewind for Windows

Rewind isn't signed for Windows yet. Everything around it is ready: the build script, the GitHub
workflow, the installer and the updater. What's missing is a certificate. Whoever issues one checks
who you are first, so that part only you can do. "You" on this page is the person who publishes Rewind.

Nothing here switches off or works around a protection of Windows.

- [Two signatures](#two-signatures)
- [Which certificate](#which-certificate)
- [A. SignPath Foundation](#a-signpath-foundation)
- [B. Certum](#b-certum)
- [C. Azure Artifact Signing](#c-azure-artifact-signing)
- [Making a release](#making-a-release)
- [Checking a file](#checking-a-file)
- [SmartScreen](#smartscreen)
- [Costs and renewal](#costs-and-renewal)
- [Rules for keys](#rules-for-keys)
- [When the publisher's name changes](#when-the-publishers-name-changes)
- [Trying it all without a certificate](#trying-it-all-without-a-certificate)

## Two signatures

| | For the updater | For Windows |
|---|---|---|
| Since | 3.0.0 | as soon as you have a certificate |
| Where | `Aybarsataks-Rewind-Setup-X.Y.Z.exe.sig` next to the setup | inside `Rewind.exe`, the setup and the uninstaller |
| Who checks it | every copy of Rewind, before it installs an update | Windows, and copies of Rewind that are signed themselves |
| Key | `%USERPROFILE%\.rewind-release\signing-key.txt`, only on your PC | with the company that issued the certificate |
| Made by | `packaging\sign-release.ps1` | `packaging\sign.ps1` |

A copy that is signed for Windows only accepts updates from the same publisher. So once you start
signing, sign every version.

## Which certificate

As of 24 December 2026. Prices change, so look at their pages before you decide.

| | Who can get it | Windows shows as publisher | Price | Signs |
|---|---|---|---|---|
| [SignPath Foundation](https://signpath.org) | open source projects that they accept | SignPath Foundation | free | on GitHub, and you approve every version |
| [Certum Open Source, in the cloud](https://shop.certum.eu/open-source-code-signing-on-simplysign.html) | a person with a valid identity document | Open Source Developer, *your name* | €49 a year | on your own PC |
| [Azure Artifact Signing](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart) | people in the USA and Canada, companies in the EU, the UK and some other countries too | your legal name | $9.99 a month | on GitHub |
| Other OV or EV certificates | mostly companies | the company | $150 to over $400 a year | on your own PC, with a hardware key |

**What I'd do:** apply to SignPath first, because it's free and GitHub does all the work. They want to see
that a project is known and maintained, and Rewind is young, so they may say no. Then take Azure if you
live in the USA or Canada, and Certum anywhere else.

Don't pay more for an EV certificate because of SmartScreen: Microsoft says they
[no longer skip its warning](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options).

The Microsoft Store is a fourth way: Microsoft signs what's in it, for free, and nobody sees a warning.
Rewind would need a second edition for that, packed as MSIX, and that doesn't exist yet.

## A. SignPath Foundation

**Identity check:** they look at the project, not at your passport. You need two-factor sign-in on GitHub
and on SignPath.

1. Read [their conditions](https://signpath.org/terms). Two of them matter here: the project's page needs
   a "Code signing policy", and only programs built from this repository may be signed. That's why
   `ffmpeg.exe` isn't signed this way.
2. Put this into `README.md` (they ask for this wording):

   ```markdown
   ## Code signing policy

   Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
   [SignPath Foundation](https://signpath.org).

   - Committer, reviewer and approver: [Aybarsatak](https://github.com/Aybarsatak)
   - Privacy: Rewind sends nothing to other computers unless you ask it to: when you share, sign in,
     use the social pages or send feedback. It also asks GitHub whether there's a new version.
   ```

3. Apply at <https://signpath.org/apply>.
4. Once they've said yes, open the project on SignPath, connect it to this repository and add two artifact
   configurations. Their names have to be exactly these.

   `files`:

   ```xml
   <artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
     <zip-file>
       <pe-file path="Rewind.exe" product-name="Aybarsatak's Rewind"><authenticode-sign/></pe-file>
       <pe-file path="uninst*.e32"><authenticode-sign/></pe-file>
     </zip-file>
   </artifact-configuration>
   ```

   `setup`:

   ```xml
   <artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
     <zip-file>
       <pe-file path="Aybarsataks-Rewind-Setup-*.exe" product-name="Aybarsatak's Rewind"><authenticode-sign/></pe-file>
     </zip-file>
   </artifact-configuration>
   ```

5. Tell GitHub. The second command asks for the token, so it doesn't stay in your command history. The
   three values come from SignPath's page.

   ```powershell
   gh api -X PUT repos/Aybarsatak/Aybarsataks-Rewind/environments/release
   gh secret set SIGNPATH_API_TOKEN --env release -R Aybarsatak/Aybarsataks-Rewind
   gh variable set SIGNPATH_ORGANIZATION_ID -R Aybarsatak/Aybarsataks-Rewind --body "<organization id>"
   gh variable set SIGNPATH_PROJECT -R Aybarsatak/Aybarsataks-Rewind --body "<project slug>"
   gh variable set SIGNPATH_POLICY -R Aybarsatak/Aybarsataks-Rewind --body "<signing policy slug>"
   gh variable set SIGN -R Aybarsatak/Aybarsataks-Rewind --body signpath
   ```

While a release is being built you get two requests on SignPath's page, first for the program and then for
the setup. The build waits up to two hours for each.

## B. Certum

**Identity check:** they compare a valid identity document with your details, see
[what they need](https://support.certum.eu/en/code-signing-required-documents/). The certificate belongs to
you as a person.

This one can't work on GitHub: before it signs, SimplySign asks for a code from your phone. So you build
and sign on your own PC.

1. Buy [Open Source Code Signing in the Cloud](https://shop.certum.eu/open-source-code-signing-on-simplysign.html)
   and do the identity check.
2. Put the SimplySign app on your phone and SimplySign Desktop on your PC, and sign in to SimplySign
   Desktop with the code from the app. Your certificate then shows up in Windows by itself.
3. Find its thumbprint:

   ```powershell
   Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Format-List Subject, Thumbprint, NotAfter
   ```

4. Build, sign and publish:

   ```powershell
   $env:REWIND_SIGN_CERT = "<thumbprint>"
   powershell -ExecutionPolicy Bypass -File packaging\build.ps1 -Sign store
   powershell -ExecutionPolicy Bypass -File packaging\publish.ps1 -Local
   ```

`-Sign store` works with every certificate that Windows can see, so also with a USB key from another
company. Set `REWIND_SIGN_TIME` to that company's time stamp address then.

For each file the script runs this:

```powershell
signtool sign /q /fd SHA256 /sha1 <thumbprint> /tr http://time.certum.pl /td SHA256 /d "Aybarsatak's Rewind" /du https://github.com/Aybarsatak/Aybarsataks-Rewind Rewind.exe
```

## C. Azure Artifact Signing

**Identity check:** for a person, Microsoft compares a government ID with your face in the Microsoft
Authenticator app. The billing account has to be of the type Individual, with the same name and address
as on the ID. They say 1 to 30 business days. It also needs a paid subscription; the free trial isn't enough.

1. Make the account ([Microsoft's guide](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart)
   has pictures and the list of regions):

   ```powershell
   az login
   az provider register --namespace "Microsoft.CodeSigning"
   az extension add --name artifact-signing
   az group create --name rewind --location EastUS
   az artifact-signing create -n <account name> -l eastus -g rewind --sku Basic
   ```

2. In the [Azure portal](https://portal.azure.com), give yourself the role **Artifact Signing Identity
   Verifier** (the account's page > Access control), then do the check under **Identity validations**. This
   part only works in the portal.
3. With the id of the finished check, make a certificate profile. `PublicTrust` is the kind that Windows
   accepts everywhere:

   ```powershell
   az artifact-signing certificate-profile create -g rewind --account-name <account name> -n release --profile-type PublicTrust --identity-validation-id <id>
   ```

4. Let GitHub sign without a password. First an app that stands for the workflow, with the right to sign
   and nothing else:

   ```powershell
   az ad app create --display-name "Rewind release"
   az ad sp create --id <appId from the first command>
   az role assignment create --assignee <appId> --role "Artifact Signing Certificate Profile Signer" --scope "/subscriptions/<subscription id>/resourceGroups/rewind/providers/Microsoft.CodeSigning/codeSigningAccounts/<account name>/certificateProfiles/release"
   ```

   Then save this as `credential.json`. The numbers in `subject` belong to this repository. Most examples
   on the internet leave them out, and then the sign-in fails.

   ```json
   {
     "name": "rewind-release",
     "issuer": "https://token.actions.githubusercontent.com",
     "subject": "repo:Aybarsatak@345999022/Aybarsataks-Rewind@1505897941:environment:release",
     "audiences": ["api://AzureADTokenExchange"]
   }
   ```

   ```powershell
   az ad app federated-credential create --id <appId> --parameters credential.json
   ```

5. Tell GitHub. The three ids aren't passwords, but nobody else needs them either.

   ```powershell
   gh api -X PUT repos/Aybarsatak/Aybarsataks-Rewind/environments/release
   gh secret set AZURE_CLIENT_ID --env release -R Aybarsatak/Aybarsataks-Rewind
   gh secret set AZURE_TENANT_ID --env release -R Aybarsatak/Aybarsataks-Rewind
   gh secret set AZURE_SUBSCRIPTION_ID --env release -R Aybarsatak/Aybarsataks-Rewind
   gh variable set AZURE_SIGN_ENDPOINT -R Aybarsatak/Aybarsataks-Rewind --body "https://eus.codesigning.azure.net"
   gh variable set AZURE_SIGN_ACCOUNT -R Aybarsatak/Aybarsataks-Rewind --body "<account name>"
   gh variable set AZURE_SIGN_PROFILE -R Aybarsatak/Aybarsataks-Rewind --body release
   gh variable set SIGN -R Aybarsatak/Aybarsataks-Rewind --body azure
   ```

   The endpoint belongs to the region: `eus` is East US, `weu` West Europe, `neu` North Europe.

To sign on your own PC instead, set `REWIND_SIGN_ENDPOINT`, `REWIND_SIGN_ACCOUNT` and `REWIND_SIGN_PROFILE`
to the same values, run `Install-Module ArtifactSigning -Scope CurrentUser` and `az login` once, and build
with `-Sign azure`.

## Making a release

1. Raise the version in `Cargo.toml`, build once so that `Cargo.lock` follows, write what's new into
   `packaging\NOTES.md`, then commit and push.
2. Push the tag:

   ```powershell
   git tag v4.1.0
   git push origin v4.1.0
   ```

3. GitHub runs the tests, builds, signs if `SIGN` is set, and puts the files into a draft that only you can
   see. The [workflow](../.github/workflows/release.yml) shows every step.
4. On your PC:

   ```powershell
   powershell -ExecutionPolicy Bypass -File packaging\publish.ps1
   ```

   It downloads the draft, checks that GitHub really built those files from the tag, checks the Windows
   signature, adds the updater's signature and asks before it publishes. This step stays on your PC on
   purpose: somebody who gets into the GitHub account still can't send an update to anybody.

With a certificate that only works on your PC, step 2 to 4 are the commands under [B](#b-certum).

It's worth protecting the `release` environment on GitHub (Settings > Environments > release): allow only
the branch `main` and tags like `v*`, so that no other branch can use the secrets.

## Checking a file

In Windows: right-click the file > Properties > Digital Signatures. Your name has to be there, and "This
digital signature is OK" behind Details.

```powershell
Get-AuthenticodeSignature .\Aybarsataks-Rewind-Setup-4.1.0.exe | Format-List Status, SignerCertificate, TimeStamperCertificate
signtool verify /pa /all /tw /v Aybarsataks-Rewind-Setup-4.1.0.exe
gh attestation verify Aybarsataks-Rewind-Setup-4.1.0.exe -R Aybarsatak/Aybarsataks-Rewind
```

The first two are about the Windows signature. The last one works for every version that GitHub built, signed
or not: it proves which commit the file was made from.

`build.ps1` does the first two for every file it signs and stops if one isn't right.

## SmartScreen

"Windows protected your PC" appears for programs that few people have downloaded yet. A signature
[doesn't remove it at once](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation):

- Without a signature, every new version starts from zero.
- With one, Windows also remembers the publisher, so new versions can profit from the old ones. Until then,
  the warning at least shows a verified name in place of "Unknown publisher".
- Microsoft names no number. It says it can take several weeks and hundreds of clean installs.
- There's no form to speed it up. What helps: always the same publisher, always the same place to
  download, and never changing a file after it was signed.

Windows 11's Smart App Control is stricter. Where it's on, it can block programs that aren't signed at all.

If Windows Security calls Rewind malware, that's something else, and Microsoft
[looks at such files](https://www.microsoft.com/en-us/wdsi/filesubmission) when their developer sends them in.

## Costs and renewal

| | Costs | Renewal |
|---|---|---|
| SignPath Foundation | nothing | they take care of the certificate; the project has to stay active and open source |
| Certum | €49 for a year, 5,000 signatures a month | buy it again before it ends, and check that the name stays exactly the same |
| [Azure](https://azure.microsoft.com/en-us/pricing/details/artifact-signing/) | $9.99 a month, 5,000 signatures a month | the certificates renew themselves, but the [identity check](https://learn.microsoft.com/en-us/azure/artifact-signing/how-to-renew-identity-validation) runs out. Azure emails you 60 days before. Do it right away: it can take 30 business days, and without it signing stops |

Files that are signed stay valid after the certificate has ended, because every signature carries a time
stamp. The scripts refuse a file that has none.

## Rules for keys

- No certificate, private key, token or password goes into this repository, into an issue or into a chat.
  That includes chats with an AI: [Microsoft advises](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options)
  against letting one create or handle release certificates.
- On GitHub they belong into the secrets of the `release` environment. The workflow never prints them, and it
  doesn't run for pull requests, so nobody else can reach them.
- Keep a copy of `%USERPROFILE%\.rewind-release` somewhere safe that isn't online. Without that key, no
  copy of Rewind can update itself any more.
- If a certificate or its key gets into the wrong hands, ask the company to revoke it right away. Rewind
  refuses updates whose certificate was revoked.

## When the publisher's name changes

Copies that are signed by one publisher refuse updates from another one. So when you change from Certum to
SignPath, for example, do it in two versions:

1. Add the new name to `ALSO_BY` in `src/update.rs` and release that version, still with the old certificate.
2. Release the next one with the new certificate.

## Trying it all without a certificate

```powershell
powershell -ExecutionPolicy Bypass -File packaging\build.ps1 -Sign test
```

This makes a throwaway certificate, signs everything with it, with a real time stamp, checks the result
and deletes the certificate again. Windows doesn't trust such files, and `publish.ps1` refuses them. It
only shows that every step works.
