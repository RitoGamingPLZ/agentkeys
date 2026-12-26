# Install agentkeys from its latest GitHub release on Windows (x64).
#
#   irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex
#
# Downloads the installer and SHA256SUMS, and runs nothing unless the checksum
# matches. Installs for your user only, without administrator rights. To
# update, quit agentkeys and run it again.
#
# Environment:
#   AGENTKEYS_VERSION              a release such as 0.1.42 (default: latest)
#   AGENTKEYS_DOWNLOAD_URL         another source of the files (mirrors, tests)
#   AGENTKEYS_VERIFY_ATTESTATION=1 also check the GitHub build provenance
#                                  (needs the GitHub CLI "gh", logged in)

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    # Windows PowerShell 5.1 may not offer TLS 1.2 by default.
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $repo = 'RitoGamingPLZ/agentkeys'
    if (Get-Process -Name agentkeys -ErrorAction SilentlyContinue) {
        throw 'agentkeys install: agentkeys is running. Quit it from its tray icon, then run this again.'
    }
    if ($env:AGENTKEYS_DOWNLOAD_URL) {
        $base = $env:AGENTKEYS_DOWNLOAD_URL.TrimEnd('/')
    } elseif ($env:AGENTKEYS_VERSION) {
        $base = "https://github.com/$repo/releases/download/app-v$($env:AGENTKEYS_VERSION)"
    } else {
        $base = "https://github.com/$repo/releases/latest/download"
    }
    $file = 'agentkeys-windows-x64-setup.exe'

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('agentkeys-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host "agentkeys install: downloading $file from $base"
        $setup = Join-Path $tmp $file
        $sums = Join-Path $tmp 'SHA256SUMS'
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile $setup
        Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums

        $want = Get-Content $sums | ForEach-Object {
            $fields = $_ -split '\s+'
            if ($fields.Count -ge 2 -and ($fields[1] -eq $file -or $fields[1] -eq "*$file")) { $fields[0] }
        } | Select-Object -First 1
        if (-not $want) { throw "agentkeys install: SHA256SUMS has no entry for $file" }
        $got = (Get-FileHash -Algorithm SHA256 -Path $setup).Hash.ToLowerInvariant()
        if ($got -ne $want.ToLowerInvariant()) {
            throw "agentkeys install: checksum mismatch for ${file}: expected $want, got $got"
        }
        Write-Host 'agentkeys install: checksum ok'
        if ($env:AGENTKEYS_VERIFY_ATTESTATION -eq '1') {
            if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
                throw 'agentkeys install: AGENTKEYS_VERIFY_ATTESTATION=1 needs the GitHub CLI (gh)'
            }
            & gh attestation verify $setup --repo $repo
            if ($LASTEXITCODE -ne 0) { throw 'agentkeys install: build provenance not verified' }
            Write-Host 'agentkeys install: build provenance verified'
        }

        $run = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
        if ($run.ExitCode -ne 0) { throw "agentkeys install: the installer failed with code $($run.ExitCode)" }
        Write-Host 'agentkeys install: installed. Start agentkeys from the Start menu.'
    } finally {
        Remove-Item -Recurse -Force -Path $tmp -ErrorAction SilentlyContinue
    }
}
