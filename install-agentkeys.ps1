# Install agentkeys from its latest GitHub release on Windows (x64).
#
#   irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex
#
# Headless CLI only:
#   $env:AGENTKEYS_CLI=1; irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex
#
# Downloads the installer (or CLI zip) and SHA256SUMS, and installs nothing
# unless the checksum matches. Installs for your user only, without admin rights.
# To update, quit agentkeys and run it again.
#
# Environment:
#   AGENTKEYS_CLI=1                install the headless agentkeys-cli.exe
#   AGENTKEYS_VERSION              a release such as 0.1.42 (default: latest)
#   AGENTKEYS_INSTALL_DIR          custom folder for -Cli (default: %LOCALAPPDATA%\agentkeys\cli)
#   AGENTKEYS_DOWNLOAD_URL         another source of the files (mirrors, tests)
#   AGENTKEYS_VERIFY_ATTESTATION=1 also check the GitHub build provenance
#                                  (needs the GitHub CLI "gh", logged in)

param(
    [switch]$Cli
)

& {
    param([bool]$installCli)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    # Windows PowerShell 5.1 may not offer TLS 1.2 by default.
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $repo = 'RitoGamingPLZ/agentkeys'
    if (-not $installCli -and (Get-Process -Name agentkeys -ErrorAction SilentlyContinue)) {
        throw 'agentkeys install: agentkeys is running. Quit it from its tray icon, then run this again.'
    }
    if ($env:AGENTKEYS_DOWNLOAD_URL) {
        $base = $env:AGENTKEYS_DOWNLOAD_URL.TrimEnd('/')
    } elseif ($env:AGENTKEYS_VERSION) {
        $base = "https://github.com/$repo/releases/download/app-v$($env:AGENTKEYS_VERSION)"
    } else {
        $base = "https://github.com/$repo/releases/latest/download"
    }
    $file = if ($installCli) { 'agentkeys-cli-windows-x64.zip' } else { 'agentkeys-windows-x64-setup.exe' }

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('agentkeys-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host "agentkeys install: downloading $file from $base"
        $pkg = Join-Path $tmp $file
        $sums = Join-Path $tmp 'SHA256SUMS'
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile $pkg
        Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums

        $want = Get-Content $sums | ForEach-Object {
            $fields = $_ -split '\s+'
            if ($fields.Count -ge 2 -and ($fields[1] -eq $file -or $fields[1] -eq "*$file")) { $fields[0] }
        } | Select-Object -First 1
        if (-not $want) { throw "agentkeys install: SHA256SUMS has no entry for $file" }
        $got = (Get-FileHash -Algorithm SHA256 -Path $pkg).Hash.ToLowerInvariant()
        if ($got -ne $want.ToLowerInvariant()) {
            throw "agentkeys install: checksum mismatch for ${file}: expected $want, got $got"
        }
        Write-Host 'agentkeys install: checksum ok'
        if ($env:AGENTKEYS_VERIFY_ATTESTATION -eq '1') {
            if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
                throw 'agentkeys install: AGENTKEYS_VERIFY_ATTESTATION=1 needs the GitHub CLI (gh)'
            }
            & gh attestation verify $pkg --repo $repo
            if ($LASTEXITCODE -ne 0) { throw 'agentkeys install: build provenance not verified' }
            Write-Host 'agentkeys install: build provenance verified'
        }

        if ($installCli) {
            $dir = if ($env:AGENTKEYS_INSTALL_DIR) { $env:AGENTKEYS_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'agentkeys\cli' }
            New-Item -ItemType Directory -Path $dir -Force | Out-Null
            Expand-Archive -Path $pkg -DestinationPath $dir -Force
            Write-Host "agentkeys install: installed $(Join-Path $dir 'agentkeys-cli.exe')"
            Write-Host "agentkeys install: add $dir to your PATH to run 'agentkeys-cli' from any terminal."
        } else {
            $run = Start-Process -FilePath $pkg -ArgumentList '/S' -Wait -PassThru
            if ($run.ExitCode -ne 0) { throw "agentkeys install: the installer failed with code $($run.ExitCode)" }
            Write-Host 'agentkeys install: installed. Start agentkeys from the Start menu.'
        }
    } finally {
        Remove-Item -Recurse -Force -Path $tmp -ErrorAction SilentlyContinue
    }
} -installCli ($Cli.IsPresent -or ($env:AGENTKEYS_CLI -eq '1'))
