# After an install over 0.1.5: one entry in "Installed apps" under the same
# name, the new version, the shortcut where it was, and the start at login
# kept. For a throwaway Windows machine only.
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'

function Assert-That($ok, $what) {
    if (-not $ok) { throw "FAIL: $what" }
    Write-Host "ok: $what"
}

$entries = @(Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' |
    Get-ItemProperty | Where-Object { $_.DisplayName -eq 'agentkeys' })
Assert-That ($entries.Count -eq 1) 'one installed app named agentkeys'
Assert-That ($entries[0].Publisher -eq 'agentkeys') 'its publisher is agentkeys'
Assert-That ($entries[0].DisplayVersion -eq $Version) "its version is $Version"

$folder = Join-Path $env:LOCALAPPDATA 'agentkeys'
foreach ($file in 'agentkeys.exe', 'agentkeys-window.exe', 'agentkeys-ask.exe', 'uninstall.exe', 'LICENSE.txt', 'THIRD-PARTY.txt') {
    Assert-That (Test-Path (Join-Path $folder $file)) "$file is installed"
}
$programs = [Environment]::GetFolderPath('Programs')
$links = @(Get-ChildItem $programs -Recurse -Filter 'agentkeys.lnk')
Assert-That ($links.Count -eq 1 -and $links[0].DirectoryName -eq $programs) 'one Start menu shortcut'
$run = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
Assert-That ($run.agentkeys -eq 'upgrade-test') 'the start at login is kept'
