# Starlings installer for Windows.
#
#   irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1 | iex
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1))) -Channel preview
#
# What it does, in order:
#   1. checks the CPU architecture (x64; ARM64 runs the x64 build under emulation);
#   2. finds the newest release on the chosen channel (stable by default);
#   3. downloads starlings-<tag>-x86_64-pc-windows-msvc.zip and SHA256SUMS;
#   4. refuses to continue unless the archive's SHA-256 is the one listed;
#   5. verifies the Sigstore signature of SHA256SUMS when cosign is installed and the
#      GitHub build provenance of the archive when gh is installed and signed in;
#   6. checks the archive holds exactly the expected files and that its starlings.exe
#      reports the release version, then copies the binaries to <Prefix>\bin
#      (default %LOCALAPPDATA%\Programs\Starlings\bin);
#   7. adds <Prefix>\bin to your user PATH unless -NoModifyPath is given.
# Nothing downloaded is executed before steps 4 and 5 passed. `starlings update` and
# `starlings uninstall` run this same script, the copy built into the binary.
#
# Under `irm | iex` a failure is reported without `exit`, which would close your shell;
# run as a file (`-File`, `starlings update`) it also sets exit code 1.
[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSReviewUnusedParameter', '', Justification = 'Read inside the script block below.')]
[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSAvoidUsingWriteHost', '', Justification = 'Messages for the person installing; functions return values, so they must not reach the pipeline.')]
param(
    [string] $Channel = $env:STARLINGS_CHANNEL,
    [string] $Version = '',
    [string] $Prefix = $env:STARLINGS_PREFIX,
    [switch] $NoModifyPath,
    [string] $Signature = 'auto',
    [string] $Provenance = 'auto',
    [string] $BaseUrl = $env:STARLINGS_INSTALL_BASE_URL,
    [switch] $DryRun,
    [switch] $Update,
    [switch] $Check,
    [switch] $Uninstall,
    [switch] $Purge,
    [switch] $Yes
)

try { & {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $Repo = if ($env:STARLINGS_REPO) { $env:STARLINGS_REPO } else { 'surya-koritala/Starlings' }
    $ApiUrl = if ($env:STARLINGS_INSTALL_API_URL) { $env:STARLINGS_INSTALL_API_URL } else { 'https://api.github.com' }
    # Keep in step with BINARIES in scripts/build_cli_archive.py.
    $Binaries = @('starlings', 'starlings-code', 'starlings-server', 'starlings-tui', 'starlingsctl')
    $LicenseFiles = @('LICENSE', 'NOTICE', 'THIRD-PARTY-LICENSES.txt')
    $Target = 'x86_64-pc-windows-msvc'
    $OnWindows = $env:OS -eq 'Windows_NT'

    function Fail([string] $Message) { throw "error: $Message" }
    function Has([string] $Name) { [bool](Get-Command $Name -ErrorAction SilentlyContinue) }
    # Run a program and collect its output and exit code. Windows PowerShell turns any
    # stderr line into a terminating error under 'Stop', and cosign and gh report on stderr.
    function Invoke-Program([string] $Program, [string[]] $Arguments) {
        $ErrorActionPreference = 'Continue'
        $output = (& $Program @Arguments 2>&1 | Out-String).Trim()
        @{ Code = $LASTEXITCODE; Output = $output }
    }

    # Values a step may change: functions write them through this table, never a scope modifier.
    $S = @{ Channel = [string] $Channel; Version = $Version; Repo = $Repo; BaseUrl = [string] $BaseUrl }
    $ModifyPath = -not ($NoModifyPath -or $env:STARLINGS_NO_MODIFY_PATH -eq '1')
    if ($S.Channel -notin @('', 'stable', 'preview')) { Fail "-Channel must be stable or preview, got '$Channel'" }
    if ($Signature -notin @('auto', 'require', 'skip')) { Fail '-Signature must be auto, require or skip' }
    if ($Provenance -notin @('auto', 'require', 'skip')) { Fail '-Provenance must be auto, require or skip' }
    if ($Check -and -not $Update) { Fail '-Check needs -Update' }
    if ($Purge -and -not $Uninstall) { Fail '-Purge needs -Uninstall' }
    if ($Repo -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*/[A-Za-z0-9._-]+$') { Fail "STARLINGS_REPO must look like owner/name, got '$Repo'" }
    if ($Version -and $Version -notmatch '^v[0-9][A-Za-z0-9._+-]*$') { Fail "-Version must be a release tag such as v0.4.0, got '$Version'" }
    $ExplicitVersion = $Version
    if (-not $Prefix) {
        if (-not $env:LOCALAPPDATA) { Fail 'LOCALAPPDATA is not set; pass -Prefix <DIR>' }
        $Prefix = Join-Path $env:LOCALAPPDATA 'Programs\Starlings'
    }
    if (-not [IO.Path]::IsPathRooted($Prefix)) { Fail "-Prefix must be an absolute path, got '$Prefix'" }
    if ($Prefix.Contains(';')) { Fail '-Prefix must not contain ;' }
    $Prefix = $Prefix.TrimEnd('\', '/')
    $BinDir = Join-Path $Prefix 'bin'
    $DocDir = Join-Path $Prefix 'share\doc\starlings'
    $ManifestDir = Join-Path $Prefix 'share\starlings'
    $Manifest = Join-Path $ManifestDir 'install-manifest'

    function Get-ReceiptEntry([string] $Key) {
        if (-not (Test-Path -LiteralPath $Manifest)) { return @() }
        @(Get-Content -LiteralPath $Manifest | Where-Object { $_.StartsWith("$Key=") } | ForEach-Object { $_.Substring($Key.Length + 1) })
    }
    function Get-ReceiptValue([string] $Key) { @(Get-ReceiptEntry $Key) | Select-Object -First 1 }

    function Test-Platform {
        $os = if ($env:STARLINGS_INSTALL_TEST_OS) { $env:STARLINGS_INSTALL_TEST_OS } elseif ($OnWindows) { 'Windows' } else { 'other' }
        if ($os -ne 'Windows') { Fail 'install.ps1 installs Starlings on Windows; on Linux and macOS use install.sh' }
        $arch = $env:STARLINGS_INSTALL_TEST_ARCH
        if (-not $arch) { $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE } }
        switch ($arch) {
            'AMD64' { }
            'ARM64' { Write-Warning 'Windows on ARM64 has no published build; the x64 build runs under emulation (not tested).' }
            default { Fail "no prebuilt archive for CPU architecture '$arch' (published: x64). Build from source instead: cargo install --locked --git https://github.com/$($S.Repo) starlings-cli" }
        }
        if ($OnWindows -and [Environment]::OSVersion.Version.Build -lt 22000) {
            Write-Warning 'The binaries are built for Windows 11 (build 22000) or newer; older Windows is not tested.'
        }
    }

    function Test-Url([string] $Url) {
        if ($Url -notmatch '^(https://|file:///|http://(127\.0\.0\.1|localhost|\[::1\])[:/])') {
            Fail "download locations must start with https://, file:/// or loopback http://, got '$Url'"
        }
    }

    function Get-Remote([string] $Url, [string] $Path) {
        if ($Url.StartsWith('file:')) {
            Copy-Item -LiteralPath ([Uri] $Url).LocalPath -Destination $Path
        } else {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Path
        }
    }

    # Tags a channel installs: stable takes vX.Y.Z; preview also takes vX.Y.Z-preview.N.
    function Get-ChannelPattern {
        if ($S.Channel -eq 'preview') { '^v[0-9]+\.[0-9]+\.[0-9]+(-preview\.[0-9]+)?$' } else { '^v[0-9]+\.[0-9]+\.[0-9]+$' }
    }

    # The newest published tag on the channel: GitHub lists releases newest first and
    # never shows drafts to anonymous callers.
    function Resolve-Channel([string] $Work) {
        $listing = Join-Path $Work 'releases'
        $pattern = Get-ChannelPattern
        try {
            Get-Remote "$ApiUrl/repos/$($S.Repo)/releases" $listing
            $releases = Get-Content -LiteralPath $listing -Raw | ConvertFrom-Json
            foreach ($release in $releases) { if ($release.tag_name -match $pattern) { return $release.tag_name } }
            return ''
        } catch {
            if ($ApiUrl -ne 'https://api.github.com') { return '' }
        }
        # The API allows 60 anonymous requests an hour; the release feed is not limited.
        Get-Remote "https://github.com/$($S.Repo)/releases.atom" $listing
        foreach ($match in [regex]::Matches((Get-Content -LiteralPath $listing -Raw), '/releases/tag/(v[^"/<]+)')) {
            if ($match.Groups[1].Value -match $pattern) { return $match.Groups[1].Value }
        }
        ''
    }

    # Semantic-version order of two release tags: true when $Left sorts after $Right.
    function Test-Newer([string] $Left, [string] $Right) {
        $l = $Left.TrimStart('v').Split('-', 2); $r = $Right.TrimStart('v').Split('-', 2)
        $core = ([version] $l[0]).CompareTo([version] $r[0])
        if ($core -ne 0) { return $core -gt 0 }
        $ap = if ($l.Count -gt 1) { $l[1] } else { '' }; $bp = if ($r.Count -gt 1) { $r[1] } else { '' }
        if ($ap -eq $bp -or ($ap -and -not $bp)) { return $false }
        if (-not $ap) { return $true }
        $x = $ap.Split('.'); $y = $bp.Split('.')
        for ($i = 0; $i -lt [Math]::Min($x.Count, $y.Count); $i++) {
            if ($x[$i] -eq $y[$i]) { continue }
            if ($x[$i] -match '^[0-9]+$' -and $y[$i] -match '^[0-9]+$') { return [int64] $x[$i] -gt [int64] $y[$i] }
            return [string]::CompareOrdinal($x[$i], $y[$i]) -gt 0
        }
        $x.Count -gt $y.Count
    }

    function Get-ExpectedHash([string] $Sums, [string] $Name) {
        $found = @()
        foreach ($line in Get-Content -LiteralPath $Sums) {
            if ($line -match '^([0-9a-fA-F]+) [ *]?(?:\./)?(.+)$' -and $Matches[2] -eq $Name) { $found += $Matches[1] }
        }
        if ($found.Count -eq 0) { Fail "SHA256SUMS does not list $Name; refusing to install" }
        if ($found.Count -gt 1) { Fail "SHA256SUMS lists $Name more than once; refusing to install" }
        if ($found[0] -notmatch '^[0-9a-f]{64}$') { Fail "SHA256SUMS has a malformed digest for $Name; refusing to install" }
        $found[0]
    }

    function Get-SigningWorkflow {
        if ($S.Version -like '*-rc.*') { 'phase1-promotion-qualification.yml' } else { 'release.yml' }
    }

    function Test-Signature([string] $Sums, [string] $ReleaseUrl) {
        if ($Signature -eq 'skip') { Write-Host 'Signature check skipped (-Signature skip).'; return }
        if (-not (Has 'cosign')) {
            if ($Signature -eq 'require') { Fail '-Signature require was given but cosign is not installed (https://docs.sigstore.dev/cosign/system_config/installation/).' }
            Write-Host 'cosign is not installed: the Sigstore signature was NOT checked.'
            Write-Host '  The SHA-256 check detects a corrupted download, not a replaced release.'
            return
        }
        $identity = "https://github.com/$($S.Repo)/.github/workflows/$(Get-SigningWorkflow)@refs/tags/$($S.Version)"
        try { Get-Remote "$ReleaseUrl/SHA256SUMS.sigstore.json" "$Sums.sigstore.json" } catch {
            Fail 'cosign is installed but the release has no SHA256SUMS.sigstore.json; refusing to install. Pass -Signature skip to accept checksum-only verification.'
        }
        $result = Invoke-Program 'cosign' @('verify-blob', '--bundle', "$Sums.sigstore.json", '--certificate-identity', $identity, '--certificate-oidc-issuer', 'https://token.actions.githubusercontent.com', $Sums)
        if ($result.Code -ne 0) { Fail "Sigstore verification of SHA256SUMS failed for identity $identity. Nothing was installed.`n$($result.Output)" }
        Write-Host "Sigstore signature of SHA256SUMS verified ($(Get-SigningWorkflow)@$($S.Version))."
    }

    function Test-Provenance([string] $Archive) {
        if ($Provenance -eq 'skip') { return }
        $signedIn = $false
        if (Has 'gh') { $signedIn = (Invoke-Program 'gh' @('auth', 'status')).Code -eq 0 }
        if (-not $signedIn) {
            if ($Provenance -eq 'require') { Fail '-Provenance require was given but gh is not installed or not signed in (gh auth login).' }
            Write-Host 'gh is not installed or not signed in: GitHub build provenance was NOT checked.'
            return
        }
        $workflow = "$($S.Repo)/.github/workflows/$(Get-SigningWorkflow)"
        $result = Invoke-Program 'gh' @('attestation', 'verify', $Archive, '--repo', $S.Repo, '--signer-workflow', $workflow, '--source-ref', "refs/tags/$($S.Version)", '--deny-self-hosted-runners')
        if ($result.Code -ne 0) { Fail "GitHub build provenance did not verify against $workflow@$($S.Version). Nothing was installed.`n$($result.Output)" }
        Write-Host "GitHub build provenance verified ($(Get-SigningWorkflow)@$($S.Version))."
    }

    # Exactly the expected binaries, plus the three license files or none of them, all at
    # the top level; anything else is refused.
    function Expand-Release([string] $Archive, [string] $Destination) {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
        try { $names = @($zip.Entries | ForEach-Object { $_.FullName } | Sort-Object { $_ } -CaseSensitive) } finally { $zip.Dispose() }
        $exes = @($Binaries | ForEach-Object { "$_.exe" })
        $plain = ($exes | Sort-Object -CaseSensitive) -join ' '
        $licensed = (($exes + $LicenseFiles) | Sort-Object -CaseSensitive) -join ' '
        $found = $names -join ' '
        if ($found -cne $plain -and $found -cne $licensed) {
            Fail "the archive does not contain exactly the expected files; refusing to install. expected: $licensed (the license files are optional); found: $found"
        }
        [IO.Compression.ZipFile]::ExtractToDirectory($Archive, $Destination)
    }

    # The user PATH as stored, without expanding %VARIABLES%, and how it is stored.
    function Get-UserPath {
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
        try {
            $value = $key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            $kind = if ($null -ne $key.GetValue('Path')) { $key.GetValueKind('Path') } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
            @($value, $kind)
        } finally { $key.Dispose() }
    }

    function Write-UserPath([string] $Value, $Kind) {
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
        try { $key.SetValue('Path', $Value, $Kind) } finally { $key.Dispose() }
        # Setting a user variable through .NET tells running programs that the environment changed.
        [Environment]::SetEnvironmentVariable('STARLINGS_INSTALLER', '1', 'User')
        [Environment]::SetEnvironmentVariable('STARLINGS_INSTALLER', $null, 'User')
    }

    # Add $BinDir to the user PATH; true when this run added it.
    function Add-PathEntry {
        if (-not $ModifyPath -or -not $OnWindows) { return $false }
        $stored, $kind = Get-UserPath
        $entries = @($stored.Split(';') | Where-Object { $_ })
        if (@($env:Path.Split(';')) -notcontains $BinDir) { $env:Path = "$env:Path;$BinDir" }  # this session too
        if ($entries -contains $BinDir) { return $false }
        Write-UserPath (($entries + $BinDir) -join ';') $kind
        $true
    }

    function Clear-PathEntry {
        if (-not $OnWindows) { return }
        $stored, $kind = Get-UserPath
        $entries = @($stored.Split(';') | Where-Object { $_ })
        if ($entries -contains $BinDir) {
            Write-UserPath (($entries | Where-Object { $_ -ne $BinDir }) -join ';') $kind
            Write-Host "Removed $BinDir from your user PATH"
        }
    }

    # A running program cannot be overwritten or deleted on Windows, but it can be renamed.
    function Move-Aside([string] $Path) {
        $aside = "$Path.$([guid]::NewGuid().ToString('N')).old"
        Move-Item -LiteralPath $Path -Destination $aside
        Remove-Item -LiteralPath $aside -Force -ErrorAction SilentlyContinue
    }

    function Write-Manifest([string] $Label, [bool] $PathAdded) {
        $lines = @("version=$Label", "channel=$($S.Channel)", "repository=$($S.Repo)", "target=$Target")
        if ($S.BaseUrl) { $lines += "base_url=$($S.BaseUrl)" }
        if ($PathAdded) { $lines += "path_user=$BinDir" }
        foreach ($name in $Binaries) { $path = Join-Path $BinDir "$name.exe"; if (Test-Path -LiteralPath $path) { $lines += "file=$path" } }
        foreach ($name in $LicenseFiles) { $path = Join-Path $DocDir $name; if (Test-Path -LiteralPath $path) { $lines += "file=$path" } }
        $staged = "$Manifest.new"
        [IO.File]::WriteAllLines($staged, [string[]] $lines)
        if (Test-Path -LiteralPath $Manifest) { [IO.File]::Replace($staged, $Manifest, [NullString]::Value) } else { [IO.File]::Move($staged, $Manifest) }
    }

    function Install-Release {
        Test-Platform
        if ($S.BaseUrl) { Test-Url $S.BaseUrl }
        Test-Url $ApiUrl
        if (-not $S.Channel) { $S.Channel = [string] (Get-ReceiptValue 'channel') }
        if (-not $S.Channel) { $S.Channel = 'stable' }
        $Channel = $S.Channel
        $work = Join-Path ([IO.Path]::GetTempPath()) "starlings-install-$([guid]::NewGuid().ToString('N'))"
        New-Item -ItemType Directory -Path $work | Out-Null
        try {
            if (-not $S.Version) {
                $S.Version = [string] (Resolve-Channel $work)
                if (-not $S.Version) {
                    $hint = if ($Channel -eq 'stable') { ' Try the preview channel: -Channel preview.' } else { '' }
                    Fail "found no published $Channel release of $($S.Repo).$hint"
                }
            }
            $Version = $S.Version
            $installed = Get-ReceiptValue 'version'
            if ($Update -and $installed -eq $Version) {
                Write-Host "Starlings $installed is the newest $Channel release; nothing to do."
                return
            } elseif ($Update -and -not $ExplicitVersion -and -not (Test-Newer $Version $installed)) {
                Write-Host "Starlings $installed is newer than $Version, the newest $Channel release; nothing to do."
                Write-Host "Install $Version anyway with: starlings update --version $Version"
                return
            } elseif ($Check) {
                Write-Host "Update available: $installed -> $Version ($Channel channel). Run: starlings update"
                return
            }
            $archiveName = "starlings-$Version-$Target.zip"
            $releaseUrl = if ($S.BaseUrl) { "$($S.BaseUrl.TrimEnd('/'))/$Version" } else { "https://github.com/$($S.Repo)/releases/download/$Version" }
            if ($DryRun) {
                Write-Host 'Dry run: nothing will be downloaded or written.'
                Write-Host "would download $releaseUrl/$archiveName"
                Write-Host "would download $releaseUrl/SHA256SUMS"
                Write-Host "would verify the archive's SHA-256 against SHA256SUMS before unpacking"
                Write-Host "would verify signatures: -Signature $Signature, -Provenance $Provenance"
                Write-Host "would install into ${BinDir}: $($Binaries -join ' ')"
                Write-Host "would record the installation in $Manifest"
                return
            }

            Write-Host "Downloading Starlings $Version for $Target ..."
            $sums = Join-Path $work 'SHA256SUMS'
            $archive = Join-Path $work $archiveName
            try { Get-Remote "$releaseUrl/SHA256SUMS" $sums } catch {
                $hint = if (-not $ExplicitVersion -and $Channel -eq 'stable') { ' Try the preview channel: -Channel preview.' } else { '' }
                Fail "could not download $releaseUrl/SHA256SUMS. Release $Version may publish no binaries (releases before v0.4.0 have none).$hint"
            }
            try { Get-Remote "$releaseUrl/$archiveName" $archive } catch { Fail "could not download $releaseUrl/$archiveName. Release $Version may not publish an archive for $Target." }
            $expected = Get-ExpectedHash $sums $archiveName
            $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
            if ($actual -ne $expected) { Fail "SHA-256 mismatch for $archiveName; refusing to install. expected: $expected actual: $actual. The download is corrupt or was altered. Nothing was installed." }
            Write-Host "SHA-256 verified: $actual"
            Test-Signature $sums $releaseUrl
            Test-Provenance $archive

            $unpacked = Join-Path $work 'unpacked'
            Expand-Release $archive $unpacked
            $run = Invoke-Program (Join-Path $unpacked 'starlings.exe') @('--version')
            $reported = $run.Output
            if ($run.Code -ne 0) { Fail "the downloaded starlings.exe does not run on this system; nothing was installed: $reported" }
            if ($reported -ne "starlings $($Version.TrimStart('v'))") { Fail "the archive for $Version reports '$reported'; refusing to install" }

            $pathKept = @(Get-ReceiptEntry 'path_user').Count -gt 0
            New-Item -ItemType Directory -Force -Path $BinDir, $ManifestDir | Out-Null
            Get-ChildItem -LiteralPath $BinDir -Filter '*.old' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
            foreach ($name in $Binaries) {
                $dest = Join-Path $BinDir "$name.exe"
                if (Test-Path -LiteralPath $dest) { Move-Aside $dest }
                Copy-Item -LiteralPath (Join-Path $unpacked "$name.exe") -Destination $dest
            }
            if (Test-Path -LiteralPath (Join-Path $unpacked 'LICENSE')) {
                New-Item -ItemType Directory -Force -Path $DocDir | Out-Null
                foreach ($name in $LicenseFiles) { Copy-Item -LiteralPath (Join-Path $unpacked $name) -Destination (Join-Path $DocDir $name) -Force }
            }
            Write-Host "Installed $($Binaries -join ' ') into $BinDir"
            $pathAdded = $false
            if (-not $Update) { $pathAdded = Add-PathEntry }
            Write-Manifest $Version ($pathKept -or $pathAdded)
            Write-Host ''
            Write-Host "Installed: $reported"
            if ($pathAdded) { Write-Host "Added $BinDir to your user PATH. Open a new terminal to use it." }
            elseif (@(([string] [Environment]::GetEnvironmentVariable('PATH')).Split([IO.Path]::PathSeparator)) -notcontains $BinDir) {
                Write-Host "$BinDir is not on your PATH."
            }
            Write-Host ''
            Write-Host 'Next: starlings --help, and docs/QUICKSTART.md to point Starlings at a model.'
            Write-Host "Update with 'starlings update'; remove with 'starlings uninstall'."
        } finally {
            Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    function Uninstall-Installation {
        if ($DryRun) { Write-Host 'Dry run: nothing will be removed.' }
        $removed = 0
        # Only the files this installer writes, at the paths it writes them to.
        $paths = @($Binaries | ForEach-Object { Join-Path $BinDir "$_.exe" }) + @($LicenseFiles | ForEach-Object { Join-Path $DocDir $_ })
        foreach ($path in $paths) {
            if (-not (Test-Path -LiteralPath $path)) { continue }
            if ($path.EndsWith('.exe')) { $removed++ }
            if ($DryRun) { Write-Host "would remove $path"; continue }
            try { Remove-Item -LiteralPath $path -Force } catch {
                # The running starlings.exe: move it out of the way; Windows lets a running program be renamed.
                Move-Item -LiteralPath $path -Destination (Join-Path ([IO.Path]::GetTempPath()) "starlings-removed-$([guid]::NewGuid().ToString('N')).old")
            }
            Write-Host "Removed $path"
        }
        if (@(Get-ReceiptEntry 'path_user').Count -gt 0) {
            if ($DryRun) { Write-Host "would remove $BinDir from your user PATH" } else { Clear-PathEntry }
        }
        if (Test-Path -LiteralPath $Manifest) {
            if ($DryRun) { Write-Host "would remove $Manifest" } else {
                Remove-Item -LiteralPath $Manifest -Force
                foreach ($dir in @($ManifestDir, $DocDir, $BinDir)) {
                    if ((Test-Path -LiteralPath $dir) -and -not (Get-ChildItem -LiteralPath $dir -Force)) { Remove-Item -LiteralPath $dir -Force }
                }
            }
        }
        if ($removed -eq 0) { Write-Host "No Starlings binaries found under $BinDir." }
        $data = if ($env:APPDATA) { Join-Path $env:APPDATA 'starlings' } else { Join-Path $HOME '.config/starlings' }
        if (-not $Purge) {
            Write-Host "Configuration and data were left in place: $data"
            Write-Host 'Delete them too with: starlings uninstall --purge'
            return
        }
        Write-Host "--purge deletes the configuration, keys, conversations and database in: $data"
        if ($DryRun) { return }
        if (-not $Yes) {
            $answer = Read-Host 'Delete them? [y/N]'
            if ($answer -notin @('y', 'Y', 'yes', 'YES')) { Fail 'kept the configuration and data; the binaries were removed' }
        }
        if (Test-Path -LiteralPath $data) { Remove-Item -LiteralPath $data -Recurse -Force; Write-Host "Deleted $data" }
        Write-Host 'A data_dir set to another directory in config.toml is not deleted; remove it yourself.'
    }

    if ($Uninstall) {
        Uninstall-Installation
    } elseif ($Update) {
        if (-not (Test-Path -LiteralPath $Manifest)) { Fail "no installation is recorded in $Manifest" }
        $recorded = Get-ReceiptValue 'repository'
        if ($recorded) { $S.Repo = $recorded }
        if (-not $S.BaseUrl) { $S.BaseUrl = [string] (Get-ReceiptValue 'base_url') }
        Install-Release
    } else {
        Install-Release
    }
} } catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    if ($PSCommandPath) { exit 1 }
}
